//! "Tune my voice": record a few seconds, hear a suggestion against what
//! there is now, and take it or leave it. The engine keeps the recording and
//! does the listening; this page only ever sees numbers.

use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, ClipboardItem, Context, Div, ElementId, FontWeight, PathPromptOptions,
    SharedString, Stateful, div, prelude::*, relative,
};
use serde::Deserialize;
use serde_json::{Value, json};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::agent_page::find_program;
use crate::app::ChainTarget;
use crate::app::{MainTab, SettingsTab, YapApp};
use crate::chain_types::ChainConfig;
use crate::effects::effect_icon;
use crate::icons::icon;
use crate::ipc::SoundCheck;
use crate::preset_files::free_name;
use crate::scale::px;
use crate::store::{import_part, new_id};
use crate::theme::Palette;
use crate::ui::{accent_button, card, icon_button, quiet, text, title};

/// What the engine calls a goal, and what people do.
const GOALS: [(&str, &str); 5] = [
    ("clearSpeech", "Clear"),
    ("warmVoice", "Warm and close"),
    ("intimateVocal", "Soft and intimate"),
    ("polishedRap", "Polished rap"),
    ("openSinging", "Open singing"),
];
const GOAL_ICONS: [&str; 5] = [
    "icons/goal-clear.svg",
    "icons/goal-close.svg",
    "icons/goal-soft.svg",
    "icons/goal-dense.svg",
    "icons/goal-open.svg",
];
const STRENGTHS: [(&str, &str); 3] = [
    ("subtle", "Subtle"),
    ("balanced", "Balanced"),
    ("bold", "Bold"),
];
const SECONDS: u32 = 12;
/// What the chain from before is saved as.
const BEFORE: &str = "Before tuning";
/// The engine lets go of a recording nobody asks about for a minute.
const KEEP_ALIVE_MS: u64 = 5_000;

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
struct Problem {
    title: String,
    detail: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Facts {
    lufs: Option<f64>,
    spread_db: Option<f64>,
    delay_ms: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
struct Step {
    effect: String,
    why: String,
    /// Where it is in the chain.
    at: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
struct Report {
    goal: String,
    strength: String,
    analysis: Value,
    chain: ChainConfig,
    steps: Vec<Step>,
    notes: Vec<String>,
    /// Why the plain voice stands for how it sounds now.
    plain: Option<String>,
    before: Facts,
    after: Facts,
    wave: Vec<f32>,
}

/// What the engine says about the recording.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct State {
    phase: String,
    seconds: f32,
    position: f32,
    peak_db: Option<f32>,
    /// What there is of the recording, until the report has it.
    wave: Vec<f32>,
    problem: Option<Problem>,
    report: Option<Report>,
    tuned: bool,
    playback: Option<SoundCheck>,
}

impl State {
    fn is_playing(&self) -> bool {
        self.playback.as_ref().is_some_and(SoundCheck::is_active)
    }

    /// Whether it changes by itself, so it is worth asking often.
    fn is_moving(&self) -> bool {
        matches!(self.phase.as_str(), "recording" | "working") || self.is_playing()
    }
}

/// A suggestion that was taken, and the way back.
struct Applied {
    before: ChainConfig,
    after: ChainConfig,
    /// The preset that keeps the chain from before, if there was one to keep.
    saved: Option<String>,
    /// The name the preset menu showed then.
    preset: Option<String>,
}

enum Sent {
    Sending,
    /// An agent finds it under this ID.
    There(String),
}

pub struct VoicePage {
    goal: usize,
    strength: usize,
    state: State,
    asked: Instant,
    /// A chosen file is being read.
    opening: bool,
    /// The preset with the old chain is being saved.
    applying: bool,
    applied: Option<Applied>,
    /// Shows what was applied, not the comparison.
    done: bool,
    program: Option<PathBuf>,
    sent: Option<Sent>,
    copied: bool,
    /// The effect whose reason is shown.
    step: usize,
}

fn index_of(list: &[(&str, &str)], id: &str) -> Option<usize> {
    list.iter().position(|(known, _)| *known == id)
}

/// "−26.0", or a dash for what could not be measured.
fn number(value: Option<f64>) -> String {
    match value {
        Some(x) if x.abs() < 0.05 => "0.0".into(),
        Some(x) => format!("{x:.1}").replace('-', "−"),
        None => "–".into(),
    }
}

/// Hands the numbers to yap-mcp, which keeps them for an agent to ask for.
/// Gives the ID it keeps them under.
fn hand_over(program: &Path, numbers: &str) -> Result<String, String> {
    let failed = || "yap-mcp couldn't take it. Run yap's setup again to update it.".to_owned();
    let mut child = Command::new(program)
        .arg("take-analysis")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()
        .map_err(|_| failed())?;
    if let Some(mut input) = child.stdin.take() {
        let _ = input.write_all(numbers.as_bytes());
    }
    let mut id = String::new();
    if let Some(output) = child.stdout.take() {
        let _ = output.take(200).read_to_string(&mut id);
    }
    let ended = child.wait().is_ok_and(|status| status.success());
    let id = id.trim();
    if ended && id.starts_with("job-") {
        Ok(id.to_owned())
    } else {
        Err(failed())
    }
}

fn message_for(id: &str) -> String {
    format!(
        "I sent you an analysis of my voice from yap. Read it with get_job {id} and tell me what you would change."
    )
}

/// The page is never wider than this, however large the window.
const WIDEST: f32 = 1200.0;
/// With this much room, what belongs together stands side by side.
const WIDE: f32 = 760.0;

fn label(content: &'static str, p: Palette) -> Div {
    text(content, 11.0, p.text_tertiary)
}

/// A part of the page, with a line over it.
fn part(p: Palette) -> Div {
    div()
        .pt_3()
        .border_t_1()
        .border_color(p.rail)
        .flex()
        .flex_col()
        .gap(px(6.0))
}

/// A key of the grid: only the chosen one has a face at rest.
fn key(id: impl Into<ElementId>, on: bool, p: Palette) -> Stateful<Div> {
    quiet(id, p)
        .w_full()
        .h(px(44.0))
        .px_2()
        .gap_2()
        .text_size(px(13.0))
        .text_color(p.text_primary)
        .font_weight(FontWeight::MEDIUM)
        .when(on, |el| el.bg(p.button_hover_bg))
}

/// The one key a page leads to.
fn main_key(id: impl Into<ElementId>, ready: bool, p: Palette) -> Stateful<Div> {
    accent_button(id, p)
        .w_full()
        .h(px(44.0))
        .when(!ready, |el| el.opacity(0.45))
}

/// A key with a picture over its name.
fn picture_key(
    id: impl Into<ElementId>,
    picture: &'static str,
    name: String,
    on: bool,
    lit: bool,
    p: Palette,
) -> Stateful<Div> {
    let ink = if lit { p.accent } else { p.text_secondary };
    key(id, on, p)
        .h(px(54.0))
        .px(px(2.0))
        .flex_col()
        .gap(px(4.0))
        .text_size(px(12.0))
        .child(icon(picture, px(18.0), ink))
        .child(div().max_w_full().truncate().child(name))
}

/// Lays keys out in rows of equal columns.
fn keys(columns: usize, all: Vec<AnyElement>) -> Div {
    let columns = columns.max(1);
    let mut grid = div().flex().flex_col().gap(px(6.0));
    let mut all = all.into_iter().peekable();
    while all.peek().is_some() {
        let mut row = div().flex().gap(px(6.0));
        for _ in 0..columns {
            row = row.child(
                div()
                    .flex_1()
                    .flex_basis(px(0.0))
                    .min_w_0()
                    .children(all.next()),
            );
        }
        grid = grid.child(row);
    }
    grid
}

/// A large number with its unit.
fn reading(value: String, unit: impl Into<SharedString>, p: Palette) -> Div {
    div()
        .flex()
        .items_end()
        .gap(px(4.0))
        .child(
            text(value, 27.0, p.text_primary)
                .line_height(px(34.0))
                .font_weight(FontWeight::LIGHT),
        )
        // On the line the number stands on.
        .child(
            text(unit, 11.0, p.text_tertiary)
                .line_height(px(14.0))
                .pb(px(5.0)),
        )
}

/// The recording, with what has played in the accent color. `whole` is how
/// many points fill the width, `size` its height and whether it is wide.
fn wave(points: &[f32], whole: usize, played: f32, size: (f32, bool), p: Palette) -> Div {
    let whole = whole.max(points.len()).max(1);
    let loudest = points.iter().copied().fold(0.02, f32::max);
    let mut row = div().h(px(size.0)).flex().items_center();
    for index in 0..whole {
        let peak = points.get(index).copied().unwrap_or(0.0);
        let on = (index as f32) < played * whole as f32;
        row = row.child(
            div()
                .flex_1()
                .h(relative((peak / loudest).clamp(0.03, 1.0)))
                .mx(px(if size.1 { 1.75 } else { 0.75 }))
                .rounded(px(1.0))
                .bg(if on {
                    p.accent
                } else {
                    p.text_tertiary.opacity(0.5)
                }),
        );
    }
    row
}

impl YapApp {
    pub fn open_voice(&mut self) {
        if self.settings_open || self.tab != MainTab::Mic {
            self.show_tab(MainTab::Mic);
        }
        if self.voice_page.is_none() {
            let saved = |key| self.prefs.text(key).unwrap_or_default().to_owned();
            let goal = index_of(&GOALS, &saved("VoiceGoal")).unwrap_or(0);
            let strength = index_of(&STRENGTHS, &saved("VoiceStrength")).unwrap_or(1);
            self.voice_page = Some(VoicePage {
                goal,
                strength,
                state: State::default(),
                asked: Instant::now(),
                opening: false,
                applying: false,
                applied: None,
                done: false,
                program: find_program(),
                sent: None,
                copied: false,
                step: 0,
            });
            self.editor_at = Instant::now();
        }
        self.edit = None;
        self.open_detail();
    }

    /// Closes the page, and the engine lets go of the recording.
    pub fn close_voice(&mut self) {
        if self.voice_page.take().is_some() {
            self.engine.send_fire_and_forget("voice.forget", json!({}));
        }
    }

    /// Asks how it goes: often while something moves, and now and then so
    /// the engine keeps the recording.
    pub fn ask_about_voice(&mut self) {
        let Some(page) = &mut self.voice_page else {
            return;
        };
        let every = if page.state.is_moving() {
            60
        } else {
            KEEP_ALIVE_MS
        };
        if page.asked.elapsed() > Duration::from_millis(every) {
            page.asked = Instant::now();
            self.engine.request("voice.state", "voice.state", json!({}));
        }
    }

    pub fn take_voice(&mut self, value: Value) {
        if let Some(page) = &mut self.voice_page
            && let Ok(state) = serde_json::from_value::<State>(value)
        {
            if state.report != page.state.report {
                page.sent = None;
                page.copied = false;
                page.step = 0;
            }
            page.state = state;
        }
    }

    fn voice(&mut self, method: &str, params: Value) {
        if let Some(page) = &mut self.voice_page {
            page.asked = Instant::now();
        }
        self.engine.request("voice", method, params);
    }

    fn record_voice(&mut self) {
        if let Some(page) = &mut self.voice_page {
            page.done = false;
        }
        self.voice("voice.record", json!({ "seconds": SECONDS }));
    }

    fn suggest_voice(&mut self) {
        let Some(page) = &self.voice_page else { return };
        let params = json!({
            "goal": GOALS[page.goal].0, "strength": STRENGTHS[page.strength].0,
        });
        self.prefs.set("VoiceGoal", params["goal"].clone());
        self.prefs.set("VoiceStrength", params["strength"].clone());
        self.voice("voice.suggest", params);
    }

    /// Lets the user pick a recording. yap's copy of it is gone as soon as
    /// the engine has read it.
    fn choose_voice_file(&mut self, cx: &mut Context<Self>) {
        let answer = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Use".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = answer.await else {
                return;
            };
            let Some(source) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(page) = &mut this.voice_page {
                    page.opening = true;
                }
                cx.notify();
            });
            let folder = std::env::temp_dir().join(format!("yap-voice-{}", new_id()));
            let made = folder.clone();
            let read = cx
                .background_executor()
                .spawn(async move {
                    import_part(&made, &source, 0.0, None).map(|clip| made.join(clip.file))
                })
                .await;
            let answer = match read {
                Err(error) => Err(error),
                Ok(path) => {
                    let asked = this.update(cx, |this, _| {
                        this.engine
                            .call_async("voice.open", json!({ "path": path }))
                    });
                    match asked {
                        Err(_) => Err(String::new()),
                        Ok(answer) => cx
                            .background_executor()
                            .spawn(async move { answer.recv_timeout(Duration::from_secs(20)) })
                            .await
                            .unwrap_or_else(|_| Err("The engine did not answer.".into())),
                    }
                }
            };
            let _ = std::fs::remove_dir_all(&folder);
            let _ = this.update(cx, |this, cx| {
                match answer {
                    // Closed in the meantime: the engine must not keep it.
                    Ok(_) if this.voice_page.is_none() => {
                        this.engine.send_fire_and_forget("voice.forget", json!({}));
                    }
                    Ok(state) => this.take_voice(state),
                    Err(error) => this.say(error),
                }
                if let Some(page) = &mut this.voice_page {
                    page.opening = false;
                    page.done = false;
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Puts the suggestion in place of the microphone's effects, once the
    /// ones from before are safe in a preset.
    fn apply_voice(&mut self, cx: &mut Context<Self>) {
        let Some(page) = &mut self.voice_page else {
            return;
        };
        let Some(report) = &page.state.report else {
            return;
        };
        if page.applying {
            return;
        }
        let after = report.chain.clone();
        // Nothing to keep, or it is what this page put there itself.
        let kept = self.mic_chain.effects.is_empty()
            || page
                .applied
                .as_ref()
                .is_some_and(|applied| applied.after == self.mic_chain);
        if kept {
            return self.put_voice(after, None);
        }
        page.applying = true;
        let name = free_name(BEFORE, &self.presets);
        let saved = name.clone();
        let answer = self
            .engine
            .call_async("presets.save", json!({ "name": name }));
        let wait = cx
            .background_executor()
            .spawn(async move { answer.recv_timeout(Duration::from_secs(20)) });
        cx.spawn(async move |this, cx| {
            let result = wait.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(page) = &mut this.voice_page {
                    page.applying = false;
                }
                match result {
                    Ok(Ok(value)) => {
                        this.take_preset_names(&value);
                        this.put_voice(after, Some(saved));
                    }
                    Ok(Err(error)) => this.say(error),
                    Err(_) => this.say("The engine did not answer, so nothing was changed."),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn put_voice(&mut self, after: ChainConfig, saved: Option<String>) {
        // Closed while the old chain was being saved: then it isn't wanted.
        let Some(page) = &mut self.voice_page else {
            return;
        };
        let before = std::mem::replace(&mut self.mic_chain, after.clone());
        match &mut page.applied {
            // The way back leads past what this page tried in between.
            Some(applied) if applied.after == before => applied.after = after,
            applied => {
                *applied = Some(Applied {
                    before,
                    after,
                    saved,
                    preset: self.preset.clone(),
                });
            }
        }
        page.done = true;
        self.use_preset_name(None);
        self.chain_changed(&ChainTarget::Mic);
        self.voice("voice.stop", json!({}));
    }

    fn undo_voice(&mut self) {
        let Some(page) = &mut self.voice_page else {
            return;
        };
        page.done = false;
        if let Some(applied) = page.applied.take() {
            self.mic_chain = applied.before;
            // Or Save would write these over the tuned preset.
            self.use_preset_name(applied.preset);
            self.chain_changed(&ChainTarget::Mic);
            self.say("Your effects from before are back.");
        }
    }

    fn send_voice(&mut self, cx: &mut Context<Self>) {
        let Some(page) = &mut self.voice_page else {
            return;
        };
        let (Some(program), Some(report)) = (page.program.clone(), &page.state.report) else {
            return;
        };
        if page.sent.is_some() {
            return;
        }
        let numbers = json!({
            "analysis": report.analysis, "goal": report.goal, "suggestedChain": report.chain,
        })
        .to_string();
        page.sent = Some(Sent::Sending);
        let work = cx
            .background_executor()
            .spawn(async move { hand_over(&program, &numbers) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                let sent = match result {
                    Ok(id) => Some(Sent::There(id)),
                    Err(error) => {
                        this.say(error);
                        None
                    }
                };
                if let Some(page) = &mut this.voice_page {
                    page.sent = sent;
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ---- Drawing ----

    /// The page's row over the effect list.
    pub fn render_voice_row(&self, cx: &mut Context<Self>, p: Palette) -> impl IntoElement + use<> {
        let open = self.voice_page.is_some() && !self.compact;
        quiet("tune-my-voice", p)
            .flex_none()
            .h(px(38.0))
            .px_2()
            .justify_start()
            .gap_2()
            .when(open, |el| el.bg(p.card_selected_bg))
            .child(icon("icons/wave.svg", px(15.0), p.accent))
            .child(text("Tune my voice", 13.0, p.text_primary).font_weight(FontWeight::MEDIUM))
            .on_click(cx.listener(|this, _, _, cx| {
                this.open_voice();
                cx.notify();
            }))
    }

    pub fn render_voice_page(&mut self, cx: &mut Context<Self>, p: Palette) -> Option<AnyElement> {
        let page = self.voice_page.as_ref()?;
        let state = &page.state;
        let goal = GOALS[page.goal].1;
        let (heading, note) = if page.done {
            (format!("{goal} is on"), "Everyone hears you like this now.")
        } else if let Some(problem) = &state.problem {
            (problem.title.clone(), "")
        } else if state.report.is_some() {
            (
                goal.to_owned(),
                "Only you hear this. Your microphone is unchanged.",
            )
        } else {
            (
                "Tune my voice".to_owned(),
                "Stays on this PC. Deleted when you close this.",
            )
        };
        let body = if page.done {
            self.render_voice_done(cx, p)
        } else if state.problem.is_some() {
            self.render_voice_problem(cx, p)
        } else if state.report.is_some() {
            self.render_voice_compare(cx, p)
        } else {
            self.render_voice_start(cx, p)
        };
        let (fade, slide) = self.editor_turn();
        let compact = self.compact;
        let close = icon_button("close-voice", "icons/close.svg", p.text_secondary, p).on_click(
            cx.listener(|this, _, _, cx| {
                this.go_back();
                cx.notify();
            }),
        );
        let words = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_end()
            .gap_x_3()
            .child(title(heading, 19.0, p).line_height(px(26.0)))
            .child(
                text(note, 12.0, p.text_tertiary)
                    .line_height(px(16.0))
                    .pb(px(3.0)),
            );
        let header = div()
            .flex()
            .items_center()
            .gap_3()
            .child(words)
            .child(close);
        let column = div()
            .w_full()
            .max_w(px(WIDEST))
            .mx_auto()
            .flex()
            .flex_col()
            .gap_3()
            .child(header)
            .child(body);
        let content = self.scrolling("voice-page", |el| el.child(column));
        Some(
            card(p)
                .flex_1()
                .min_w_0()
                .h_full()
                .p(px(if compact { 12.0 } else { 18.0 }))
                .child(
                    div()
                        .size_full()
                        .relative()
                        .top(px(slide))
                        .opacity(fade)
                        .child(content),
                )
                .into_any_element(),
        )
    }

    fn voice_is_wide(&self) -> bool {
        // The effect list takes the rest.
        let list = if self.compact { 48.0 } else { 372.0 };
        self.width - list >= WIDE
    }

    /// The wave gets the height that is left, the same on every step.
    fn voice_wave_size(&self) -> (f32, bool) {
        if self.voice_is_wide() {
            ((self.height - 636.0).clamp(62.0, 220.0), true)
        } else {
            (62.0, false)
        }
    }

    /// Side by side where there is room, or below each other.
    fn voice_pair(&self, left: Div, right: Div) -> Div {
        if self.voice_is_wide() {
            let half = |el: Div| el.flex_1().flex_basis(px(0.0)).min_w_0();
            div()
                .flex()
                .gap(px(28.0))
                .child(half(left))
                .child(half(right))
        } else {
            div().flex().flex_col().gap_3().child(left).child(right)
        }
    }

    /// How many keys with a picture fit next to each other.
    fn voice_columns(&self, count: usize) -> usize {
        if self.voice_is_wide() {
            count
        } else if self.width < 480.0 {
            3
        } else if count > 5 {
            count.div_ceil(2)
        } else {
            count.max(3)
        }
    }

    /// Record, or a file.
    fn voice_sources(&self, again: bool, cx: &mut Context<Self>, p: Palette) -> Vec<AnyElement> {
        let opening = self.voice_page.as_ref().is_some_and(|page| page.opening);
        let dot = div().flex_none().size(px(10.0)).rounded(px(5.0)).bg(p.red);
        let record = if self.is_running() {
            key("voice-record", false, p)
                .child(dot)
                .child(if again { "Record again" } else { "Record" })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.record_voice();
                    cx.notify();
                }))
        } else {
            key("voice-start", false, p)
                .child("Start audio to record")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_audio();
                    cx.notify();
                }))
        };
        let file = key("voice-file", false, p)
            .child(if opening {
                "Reading it…"
            } else {
                "Choose a file"
            })
            .when(opening, |el| el.opacity(0.5))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !opening {
                    this.choose_voice_file(cx);
                }
            }));
        vec![record.into_any_element(), file.into_any_element()]
    }

    /// Subtle, Balanced, Bold. `chosen` runs once one is picked.
    fn voice_strengths(&self, chosen: fn(&mut Self), cx: &mut Context<Self>, p: Palette) -> Div {
        let now = self.voice_page.as_ref().map(|page| page.strength);
        let wide = self.voice_is_wide();
        let all = STRENGTHS
            .into_iter()
            .enumerate()
            .map(|(index, (id, name))| {
                key(id, now == Some(index), p)
                    .h(px(if wide { 44.0 } else { 34.0 }))
                    .child(name)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(page) = &mut this.voice_page {
                            page.strength = index;
                        }
                        chosen(this);
                        cx.notify();
                    }))
                    .into_any_element()
            });
        part(p)
            .child(label("How much", p))
            .child(keys(3, all.collect()))
    }

    fn render_voice_start(&mut self, cx: &mut Context<Self>, p: Palette) -> Div {
        let Some(page) = &self.voice_page else {
            return div();
        };
        let (goal, state) = (page.goal, page.state.clone());
        let size = self.voice_wave_size();
        let phase = state.phase.as_str();
        let recording = phase == "recording";
        let (ready, working) = (phase == "ready", phase == "working");
        let there = ready || working;
        let (seconds, unit) = if recording {
            (state.position, format!("of {:.0} seconds", state.seconds))
        } else if there {
            (state.seconds, "seconds".to_owned())
        } else {
            (0.0, format!("of {SECONDS} seconds"))
        };
        let hint = match state.peak_db {
            Some(peak) if recording && peak > -1.0 => text(
                "Too loud. Turn your microphone down a little.",
                11.0,
                p.amber,
            ),
            Some(peak) if recording => text(
                format!("Loudest so far {peak:.0} dB"),
                11.0,
                p.text_tertiary,
            ),
            None if recording => text("Nothing to hear yet", 11.0, p.text_tertiary),
            _ if there => div(),
            _ => text(
                "Talk or sing the way you usually do. In a call, the others still hear you.",
                11.0,
                p.text_tertiary,
            ),
        };
        let played = if recording {
            state.position / state.seconds.max(0.1)
        } else {
            0.0
        };
        let points = if there { state.wave.len() } else { 120 };
        let sources = if recording {
            let stop = key("voice-stop-recording", false, p)
                .child(icon("icons/stop.svg", px(13.0), p.red))
                .child("Stop")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.voice("voice.stop", json!({}));
                    cx.notify();
                }));
            keys(1, vec![stop.into_any_element()])
        } else {
            keys(2, self.voice_sources(there, cx, p)).when(working, |el| el.invisible())
        };
        let goals = GOALS
            .into_iter()
            .enumerate()
            .map(|(index, (id, name))| {
                let on = index == goal;
                picture_key(id, GOAL_ICONS[index], name.to_owned(), on, on, p)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(page) = &mut this.voice_page {
                            page.goal = index;
                        }
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();
        let show = main_key("voice-show", ready, p)
            .child(if working { "Listening…" } else { "Show me" })
            .on_click(cx.listener(move |this, _, _, cx| {
                if ready {
                    this.suggest_voice();
                    cx.notify();
                }
            }));
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(wave(&state.wave, points, played, size, p))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_end()
                    .justify_between()
                    .gap_x_3()
                    .child(reading(format!("{seconds:.1}"), unit, p))
                    .child(hint.line_height(px(14.0)).pb(px(5.0))),
            )
            .child(self.voice_pair(
                part(p).child(label("Your voice", p)).child(sources),
                self.voice_strengths(|_| {}, cx, p),
            ))
            .child(
                part(p)
                    .child(label("It should sound", p))
                    .child(keys(self.voice_columns(GOALS.len()), goals)),
            )
            .child(if self.voice_is_wide() {
                let blank = || div().into_any_element();
                keys(3, vec![blank(), show.into_any_element(), blank()])
            } else {
                div().child(show)
            })
    }

    fn render_voice_compare(&mut self, cx: &mut Context<Self>, p: Palette) -> Div {
        let Some(page) = &self.voice_page else {
            return div();
        };
        let Some(report) = page.state.report.clone() else {
            return div();
        };
        let applying = page.applying;
        let size = self.voice_wave_size();
        let chosen = page.step.min(report.steps.len().saturating_sub(1));
        let (tuned, playing) = (page.state.tuned, page.state.is_playing());
        let working = page.state.phase == "working";
        let playback = page.state.playback.clone().unwrap_or_default();
        let played = if playing && playback.phase == "playing" {
            playback.position / playback.seconds.max(0.1)
        } else {
            0.0
        };
        let play = key("voice-play", false, p)
            .child(icon(
                if playing {
                    "icons/stop.svg"
                } else {
                    "icons/play.svg"
                },
                px(13.0),
                p.text_primary,
            ))
            .child(if playing { "Stop" } else { "Play" })
            .when(working, |el| el.opacity(0.45))
            .on_click(cx.listener(move |this, _, _, cx| {
                if playing {
                    this.voice("voice.stop", json!({}));
                } else if !working {
                    this.voice("voice.play", json!({ "tuned": tuned }));
                }
                cx.notify();
            }));
        let mut listen = vec![play.into_any_element()];
        for (id, name, is) in [("voice-now", "Now", false), ("voice-tuned", "Tuned", true)] {
            listen.push(
                key(id, tuned == is, p)
                    .child(name)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(page) = &mut this.voice_page {
                            page.state.tuned = is;
                        }
                        this.voice("voice.compare", json!({ "tuned": is }));
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        let fact = |first: bool, name: &'static str, unit, was: Option<f64>, is: Option<f64>| {
            let (was, is) = (was.map(|x| number(Some(x))), number(is));
            let before = was.filter(|was| *was != is);
            div()
                .flex_1()
                .flex_basis(px(0.0))
                .min_w_0()
                .when(!first, |el| el.pl_3().border_l_1().border_color(p.rail))
                .child(label(name, p).truncate())
                .child(reading(is, unit, p))
                .children(before.map(|was| text(format!("was {was}"), 11.0, p.text_tertiary)))
        };
        let (was, is) = (&report.before, &report.after);
        // A plugin's own delay is not known here.
        let delay = report.plain.is_none().then_some(was.delay_ms);
        let facts = div()
            .flex()
            .gap_3()
            .child(fact(true, "Loudness", "LUFS", was.lufs, is.lufs))
            .child(fact(
                false,
                "Loud to quiet words",
                "dB",
                was.spread_db,
                is.spread_db,
            ))
            .child(fact(false, "Added delay", "ms", delay, Some(is.delay_ms)));
        let steps = report
            .steps
            .iter()
            .enumerate()
            .map(|(index, step)| {
                let picture = report
                    .chain
                    .effects
                    .get(step.at)
                    .map_or("icons/wave.svg", effect_icon);
                let name = step.effect.clone();
                picture_key(
                    ("voice-step", index),
                    picture,
                    name,
                    index == chosen,
                    true,
                    p,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(page) = &mut this.voice_page {
                        page.step = index;
                    }
                    cx.notify();
                }))
                .into_any_element()
            })
            .collect();
        let why = report.steps.get(chosen).map(|step| step.why.clone());
        let notes = report
            .notes
            .iter()
            .map(|note| text(note.clone(), 12.0, p.amber));
        let mut ends = vec![
            key("voice-back", false, p)
                .child("Start over")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.voice("voice.forget", json!({}));
                    cx.notify();
                }))
                .into_any_element(),
        ];
        ends.extend(self.render_voice_send(cx, p));
        let ready = !working && !applying;
        ends.push(
            main_key("voice-apply", ready, p)
                .child(if working { "Listening…" } else { "Apply" })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if ready {
                        this.apply_voice(cx);
                        cx.notify();
                    }
                }))
                .into_any_element(),
        );
        let small = |words: String| text(words, 11.0, p.text_tertiary).text_center();
        let sent = self.voice_page.as_ref().and_then(|page| {
            page.program.as_ref()?;
            Some(match page.sent {
                Some(Sent::There(_)) => "Your AI app can read the numbers now. Tell it to look.",
                _ => "Your AI app gets these measurements and settings, no sound.",
            })
        });
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(wave(&report.wave, 0, played, size, p))
            .child(facts)
            .children(notes)
            .child(
                self.voice_pair(
                    part(p)
                        .child(label("Listen", p))
                        .child(keys(3, listen))
                        .children(playback.error.map(|e| text(e, 12.0, p.amber).text_center()))
                        .children(report.plain.clone().map(|why| small(format!("Now: {why}")))),
                    self.voice_strengths(Self::suggest_voice, cx, p),
                ),
            )
            .child(
                part(p)
                    .child(label("What it does", p))
                    .child(keys(self.voice_columns(report.steps.len()), steps))
                    .children(why.map(|why| text(why, 12.5, p.text_secondary).text_center())),
            )
            .child(keys(ends.len(), ends))
            .children(sent.map(|words| small(words.to_owned())))
    }

    /// Only for those who have yap-mcp, and only when pressed.
    fn render_voice_send(&self, cx: &mut Context<Self>, p: Palette) -> Option<AnyElement> {
        let page = self.voice_page.as_ref()?;
        page.program.as_ref()?;
        let send = key("voice-send", false, p);
        Some(match &page.sent {
            None | Some(Sent::Sending) => {
                let sending = page.sent.is_some();
                send.child("Send to my AI app")
                    .when(sending, |el| el.opacity(0.45))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.send_voice(cx);
                        cx.notify();
                    }))
                    .into_any_element()
            }
            Some(Sent::There(id)) => {
                let message = message_for(id);
                send.child(if page.copied {
                    "Copied"
                } else {
                    "Copy a message for it"
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(message.clone()));
                    if let Some(page) = &mut this.voice_page {
                        page.copied = true;
                    }
                    cx.notify();
                }))
                .into_any_element()
            }
        })
    }

    fn render_voice_done(&self, cx: &mut Context<Self>, p: Palette) -> Div {
        let page = self.voice_page.as_ref();
        let applied = page.and_then(|page| page.applied.as_ref());
        let points = page
            .and_then(|page| page.state.report.as_ref())
            .map(|report| report.wave.as_slice())
            .unwrap_or_default();
        let kept = applied
            .and_then(|a| a.saved.as_deref())
            .map(|name| format!("Your effects from before are saved as “{name}”."));
        let edited = applied.is_some_and(|a| a.after != self.mic_chain);
        let choices = vec![
            key("voice-undo", false, p)
                .child("Undo")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.undo_voice();
                    cx.notify();
                }))
                .into_any_element(),
            key("voice-save", false, p)
                .child("Save as preset")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.run(crate::menu::Action::NamePreset, window, cx);
                    cx.notify();
                }))
                .into_any_element(),
            key("voice-compare", false, p)
                .child("Compare again")
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(page) = &mut this.voice_page {
                        page.done = false;
                    }
                    cx.notify();
                }))
                .into_any_element(),
        ];
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(wave(points, 0, 1.0, self.voice_wave_size(), p))
            .children(kept.map(|kept| text(kept, 13.0, p.text_secondary)))
            .when(edited, |el| {
                el.child(text(
                    "You changed the effects since. Undo goes back to before the tuning, without those changes.",
                    12.5,
                    p.amber,
                ))
            })
            .child(part(p).child(keys(3, choices)))
    }

    fn render_voice_problem(&self, cx: &mut Context<Self>, p: Palette) -> Div {
        let state = self.voice_page.as_ref().map(|page| &page.state);
        let points = state.map(|s| s.wave.as_slice()).unwrap_or_default();
        let detail = state
            .and_then(|state| state.problem.as_ref())
            .map(|problem| problem.detail.clone())
            .unwrap_or_default();
        let mut choices = self.voice_sources(true, cx, p);
        choices.push(
            key("voice-settings", false, p)
                .child("Microphone settings")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.show_settings(SettingsTab::Audio);
                    cx.notify();
                }))
                .into_any_element(),
        );
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(wave(points, 120, 0.0, self.voice_wave_size(), p))
            .child(text(detail, 13.0, p.text_secondary))
            .child(part(p).child(keys(3, choices)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_short_and_never_minus_zero() {
        assert_eq!(number(Some(-25.94)), "−25.9");
        assert_eq!(number(Some(-0.01)), "0.0");
        assert_eq!(number(None), "–");
    }

    #[test]
    fn every_goal_has_a_picture_of_its_own() {
        for name in GOAL_ICONS {
            let found = gpui::AssetSource::load(&crate::icons::YapAssets, name).unwrap();
            assert!(found.is_some(), "{name}");
        }
    }

    /// The words of the engine's `voice_work`, as this page reads them.
    #[test]
    fn what_the_engine_says_is_understood() {
        let state: State = serde_json::from_value(json!({
            "phase": "tuned", "seconds": 12.0, "position": 12.0, "peakDb": -9.5, "problem": null,
            "tuned": true,
            "report": {
                "goal": "polishedRap", "strength": "bold", "analysis": { "durationS": 12.0 },
                "chain": { "bypassed": false, "effects": [{ "kind": "compressor", "enabled": true, "ratio": 3.0 }] },
                "steps": [{ "effect": "Compressor", "why": "evens out words", "at": 0 }], "notes": [],
                "plain": null,
                "before": { "lufs": -26.0, "spreadDb": 16.0, "noiseFloorDb": null, "delayMs": 0.0 },
                "after": { "lufs": -18.0, "spreadDb": 11.0, "noiseFloorDb": null, "delayMs": 0.0 },
                "playedAtLufs": -18.0, "wave": [0.1, 0.5]
            },
            "playback": { "phase": "playing", "seconds": 12.0, "position": 3.0, "peakDb": null, "output": "Headphones", "error": null }
        }))
        .unwrap();
        assert!(state.is_playing() && state.is_moving());
        let report = state.report.unwrap();
        assert_eq!(report.chain.effects.len(), 1);
        assert_eq!(report.before.spread_db, Some(16.0));
        assert!(index_of(&GOALS, &report.goal).is_some());
        assert!(index_of(&STRENGTHS, &report.strength).is_some());
        let empty: State = serde_json::from_value(json!({ "phase": "empty" })).unwrap();
        assert!(!empty.is_moving() && empty.report.is_none());
    }
}
