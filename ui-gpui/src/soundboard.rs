//! The Soundboard page: pads that play into the mix, and an editor for the
//! chosen sound's name, volume and trim.

use std::path::PathBuf;

use gpui::{
    AnyElement, ClickEvent, Context, ExternalPaths, Hsla, MouseButton, ObjectFit,
    PathPromptOptions, Pixels, Point, ScrollEvent, Window, canvas, div, fill, img,
    linear_color_stop, linear_gradient, point, prelude::*, relative, rgb, size,
};
use serde_json::{Value, json};

use crate::app::{Drag, EditTarget, Ghost, YapApp};
use crate::hotkeys;
use crate::icons::icon;
use crate::menu::{Action, MenuKind};
use crate::pictures::{is_picture, keep_picture};
use crate::scale::{dense, dp, px};
use crate::store::{
    MAX_SOUNDS, PAD_COLORS, SOUND_EXTENSIONS, SoundClip, cut_sound, import_sound, wave_peaks,
};
use crate::theme::Palette;
use crate::ui::{
    Tip, accent_button, button, card, hover_button, icon_button, id, lit_button, quiet, text, title,
};
use crate::values::ValueId;

pub const VIEWS: [&str; 4] = ["Small", "Medium", "Large", "List"];
/// How finely a sound's wave is known, for a close look at a long one.
const WAVE_POINTS: usize = 12_000;
/// From one bar of the wave to the next, and how wide one is.
const BAR: (f32, f32) = (3.0, 2.0);
/// The closest look at a wave, in milliseconds.
const CLOSEST: f64 = 250.0;

#[derive(Clone)]
struct DraggedSound(usize);

fn seconds(ms: f64) -> String {
    let seconds = ms / 1000.0;
    if seconds >= 60.0 {
        format!("{}:{:02}", seconds as u64 / 60, seconds as u64 % 60)
    } else {
        format!("{seconds:.1} s")
    }
}

/// The part of a wave that shows once it is `closer` times as close, with what
/// is at `at` (a share of what shows) staying where it is.
fn zoomed(view: (f64, f64), at: f64, closer: f64, least: f64) -> (f64, f64) {
    let wide = view.1 - view.0;
    let next = (wide / closer).clamp(least.min(1.0), 1.0);
    let from = (view.0 + at * (wide - next)).clamp(0.0, 1.0 - next);
    (from, from + next)
}

/// The loudest of `peaks` in each of `count` equal parts of `view`.
fn bars(peaks: &[f32], view: (f64, f64), count: usize) -> Vec<f32> {
    let place = |share: f64| (share * peaks.len() as f64) as usize;
    (0..count)
        .map(|bar| {
            let at = |bar: usize| view.0 + (view.1 - view.0) * bar as f64 / count as f64;
            let from = place(at(bar)).min(peaks.len());
            let to = place(at(bar + 1)).max(from + 1).min(peaks.len());
            peaks[from..to].iter().copied().fold(0.0, f32::max)
        })
        .collect()
}

impl YapApp {
    pub fn play_sound(&mut self, clip: &str) {
        if !self.is_running() {
            self.say("Start audio to play sounds.");
            return;
        }
        self.play_region(clip);
    }

    /// Plays the part of a sound its trim keeps, or stops it. Audio must be
    /// running, or on its way: the engine says so if it is not.
    pub fn play_region(&mut self, clip: &str) {
        if self.playing.iter().any(|sound| sound.id == clip) {
            self.engine
                .request("sounds", "sounds.stop", json!({ "id": clip }));
            return;
        }
        if let Some(clip) = self.board.clip(clip) {
            let params = self.sound_params(clip);
            // Its own tag: asking for what plays stays quiet about errors, this must not.
            self.engine.request("sound.played", "sounds.play", params);
        }
    }

    /// The trim editor's play button: hear the part that is kept. Right after
    /// a download audio may not run yet, so start it and play once it does
    /// instead of refusing.
    pub fn preview_clip(&mut self, clip: &str) {
        if self.is_running() {
            self.pending_preview = None;
            self.play_region(clip);
        } else if self.pending_preview.as_deref() == Some(clip) {
            self.pending_preview = None;
        } else {
            self.pending_preview = Some(clip.to_owned());
            self.engine.start_audio();
            self.say("Starting audio…");
        }
    }

    /// Whether the whole track stays, so it can be trimmed again and cut
    /// into more sounds. Remembered; off keeps only the part that plays.
    pub fn keep_full_track(&self) -> bool {
        self.prefs.flag("KeepFullTrack", true)
    }

    pub fn set_keep_full_track(&mut self, keep: bool) {
        self.prefs.set("KeepFullTrack", json!(keep));
    }

    /// Another sound from the same track, trimmed as this one is now, ready
    /// to trim to a different part.
    pub fn duplicate_clip(&mut self, clip: &str, cx: &mut Context<Self>) {
        match self.board.duplicate(clip) {
            Some(made) => {
                let id = made.id.clone();
                self.edit_sound(&id, cx);
                self.say("Made another sound from this track. Trim it to its part.");
            }
            None => self.say(format!("The soundboard holds up to {MAX_SOUNDS} sounds.")),
        }
    }

    pub fn delete_sound(&mut self, clip: &str) {
        self.engine
            .request("sounds", "sounds.stop", json!({ "id": clip }));
        self.board.remove(clip);
        self.set_hotkey(&crate::hotkeys::pad(clip), None);
        if self.selected_clip.as_deref() == Some(clip) {
            self.selected_clip = None;
        }
    }

    /// What the engine needs to play a sound.
    pub fn sound_params(&self, clip: &SoundClip) -> Value {
        let mut params = json!({
            "id": clip.id, "path": self.board.path_of(clip),
            "startMs": clip.start_ms, "gain": clip.volume,
        });
        if clip.end_ms.is_some() {
            params["endMs"] = json!(clip.end());
        }
        params
    }

    pub fn edit_sound(&mut self, clip: &str, cx: &mut Context<Self>) {
        if self.selected_clip.as_deref() != Some(clip) {
            self.wave_view = (0.0, 1.0);
        }
        self.selected_clip = Some(clip.to_owned());
        if !self.waves.contains_key(clip) {
            self.read_wave(clip, cx);
        }
    }

    fn read_wave(&mut self, clip: &str, cx: &mut Context<Self>) {
        let Some(sound) = self.board.clip(clip) else {
            return;
        };
        let (id, file, path) = (
            clip.to_owned(),
            sound.file.clone(),
            self.board.path_of(sound),
        );
        let work = cx
            .background_executor()
            .spawn(async move { wave_peaks(&path, WAVE_POINTS) });
        cx.spawn(async move |this, cx| {
            let peaks = work.await;
            let _ = this.update(cx, |this, cx| {
                // It can have been cut meanwhile.
                if this.board.clip(&id).is_some_and(|clip| clip.file == file) {
                    this.waves.insert(id, peaks);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Moves an end of the part that plays to `at`, a share of the whole sound.
    pub fn trim(&mut self, clip: &str, end: bool, at: f64) {
        if let Some(length) = self.board.clip(clip).map(|clip| clip.duration_ms) {
            self.trim_to(clip, end, at * length);
        }
    }

    /// Moves an end of the part that plays to `ms` from the sound's start.
    pub fn trim_to(&mut self, clip: &str, end: bool, ms: f64) {
        const SHORTEST: f64 = 50.0;
        if let Some(clip) = self.board.clip_mut(clip) {
            if end {
                let ms = ms.max(clip.start_ms + SHORTEST).min(clip.duration_ms);
                clip.end_ms = (ms < clip.duration_ms - 1.0).then_some(ms);
            } else {
                clip.start_ms = ms.min(clip.end() - SHORTEST).max(0.0);
            }
            self.save_board = true;
        }
    }

    /// Where the pointer is in the whole sound that is edited, as a share.
    pub fn wave_share(&self, at: Point<Pixels>) -> Option<f64> {
        let bounds = self.anchors.borrow().get("wave").copied()?;
        let share = dp(at.x - bounds.origin.x) / dp(bounds.size.width).max(1.0);
        let (from, to) = self.wave_view;
        Some(from + f64::from(share.clamp(0.0, 1.0)) * (to - from))
    }

    /// The wheel looks closer at the wave, or moves along it with Shift.
    fn wheel_wave(&mut self, length: f64, event: &ScrollEvent) {
        let Some(bounds) = self.anchors.borrow().get("wave").copied() else {
            return;
        };
        let delta = event.delta.pixel_delta(px(1.0));
        let (x, y) = (f64::from(dp(delta.x)), f64::from(dp(delta.y)));
        let step = |delta: f64| {
            if event.delta.precise() {
                (delta / 40.0).clamp(-1.0, 1.0)
            } else {
                delta.signum() * f64::from(u8::from(delta != 0.0))
            }
        };
        let (from, to) = self.wave_view;
        // Windows turns the wheel sideways while Shift is down.
        if x != 0.0 || event.modifiers.shift {
            let turn = if x == 0.0 { y } else { x };
            let wide = to - from;
            let next = (from - step(turn) * wide * 0.15).clamp(0.0, 1.0 - wide);
            self.wave_view = (next, next + wide);
        } else {
            let at = dp(event.position.x - bounds.origin.x) / dp(bounds.size.width).max(1.0);
            let at = f64::from(at.clamp(0.0, 1.0));
            let least = CLOSEST / length.max(1.0);
            self.wave_view = zoomed(self.wave_view, at, 1.35f64.powf(step(y)), least);
        }
    }

    /// Keeps only the part of a sound that plays.
    fn cut_clip(&mut self, clip: &str, cx: &mut Context<Self>) {
        let Some(sound) = self.board.clip(clip).cloned() else {
            return;
        };
        self.engine
            .request("sounds", "sounds.stop", json!({ "id": clip }));
        let folder = self.board.folder.clone();
        let before = sound.clone();
        let work = cx
            .background_executor()
            .spawn(async move { cut_sound(&folder, &sound) });
        cx.spawn(async move |this, cx| {
            let cut = work.await;
            let _ = this.update(cx, |this, cx| {
                match cut {
                    Ok((file, length)) => {
                        let old = this.board.clip_mut(&before.id).filter(|clip| {
                            // Unless it was cut or deleted meanwhile.
                            clip.file == before.file
                        });
                        let Some(clip) = old else {
                            return this.board.discard(&file);
                        };
                        clip.file = file;
                        clip.duration_ms = length;
                        // An end that was moved meanwhile stays where it was put.
                        clip.start_ms = (clip.start_ms - before.start_ms).max(0.0);
                        clip.end_ms = clip
                            .end_ms
                            .map(|end| end - before.start_ms)
                            .filter(|end| *end > clip.start_ms && *end < length - 1.0);
                        this.board.save();
                        this.board.discard(&before.file);
                        this.waves.remove(&before.id);
                        this.wave_view = (0.0, 1.0);
                        this.read_wave(&before.id, cx);
                    }
                    Err(problem) => this.say(problem),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn choose_picture(&mut self, clip: String, cx: &mut Context<Self>) {
        let answer = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Use as picture".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = answer.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = this.update(cx, |this, cx| this.take_picture(clip, path, cx));
            }
        })
        .detach();
    }

    /// Gives a sound the picture in a file.
    fn take_picture(&mut self, clip: String, path: PathBuf, cx: &mut Context<Self>) {
        if !is_picture(&path) {
            self.say("Choose a picture, such as a PNG, JPG, WEBP or GIF.");
            return;
        }
        let folder = self.board.folder.clone();
        let work = cx
            .background_executor()
            .spawn(async move { keep_picture(&folder, &path) });
        cx.spawn(async move |this, cx| {
            let kept = work.await;
            let _ = this.update(cx, |this, cx| {
                match kept {
                    Ok(file) => this.set_picture(&clip, Some(file)),
                    Err(problem) => this.say(problem),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Puts a picture from the soundboard's folder on a sound, or takes it off.
    pub fn set_picture(&mut self, clip: &str, file: Option<String>) {
        let old = match self.board.clip_mut(clip) {
            Some(clip) => std::mem::replace(&mut clip.image, file),
            // Deleted while the picture was read.
            None => file,
        };
        self.board.save();
        if let Some(old) = old {
            self.board.discard(&old);
        }
    }

    /// Files dropped on a sound: a picture is for it, sounds are new ones.
    fn drop_on_pad(&mut self, clip: &str, paths: &[PathBuf], cx: &mut Context<Self>) {
        match paths.iter().find(|path| is_picture(path)) {
            Some(picture) => self.take_picture(clip.to_owned(), picture.clone(), cx),
            None => self.import_sounds(paths.to_vec(), cx),
        }
    }

    pub fn choose_sounds(&mut self, cx: &mut Context<Self>) {
        let answer = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Add sounds".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = answer.await {
                let _ = this.update(cx, |this, cx| this.import_sounds(paths, cx));
            }
        })
        .detach();
    }

    pub fn import_sounds(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let room = MAX_SOUNDS.saturating_sub(self.board.clips.len() + self.importing);
        let pictures = paths.iter().any(|path| is_picture(path));
        let sounds: Vec<PathBuf> = paths
            .into_iter()
            .filter(|path| {
                let extension = path
                    .extension()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_lowercase();
                SOUND_EXTENSIONS.contains(&extension.as_str())
            })
            .collect();
        if sounds.is_empty() && pictures {
            self.say("Drop a picture on a sound to put it there.");
        } else if sounds.is_empty() {
            self.say("Choose audio or video files, such as MP3, WAV or MP4.");
        } else if sounds.len() > room {
            self.say(format!("The soundboard holds up to {MAX_SOUNDS} sounds."));
        }
        for path in sounds.into_iter().take(room) {
            self.importing += 1;
            let folder = self.board.folder.clone();
            let work = cx
                .background_executor()
                .spawn(async move { import_sound(&folder, &path) });
            cx.spawn(async move |this, cx| {
                let result = work.await;
                let _ = this.update(cx, |this, cx| {
                    this.importing -= 1;
                    match result {
                        Ok(clip) => {
                            this.board.clips.push(clip);
                            this.board.save();
                        }
                        Err(error) => this.say(error),
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    pub fn board_view(&self) -> usize {
        self.prefs
            .text("SoundboardView")
            .and_then(|v| VIEWS.iter().position(|n| *n == v))
            .unwrap_or(1)
    }

    pub fn render_soundboard(
        &mut self,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> impl IntoElement + use<> {
        let compact = self.compact;
        let view = self.board_view();
        let playing = !self.playing.is_empty();
        let left = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .child(
                button("add-sounds", p)
                    .child(icon("icons/plus.svg", px(13.0), p.accent))
                    .when(!compact, |el| el.child("Add sounds"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.run(Action::ImportSounds, window, cx)
                    })),
            )
            .child(
                button("link-sound", p)
                    .child(icon("icons/link.svg", px(14.0), p.accent))
                    .when(!compact, |el| el.child("From a link"))
                    .tooltip(move |_, cx| {
                        let says = "Get the sound of a video or a song from the web";
                        cx.new(|_| Tip(says.into(), p)).into()
                    })
                    .on_click(
                        cx.listener(|this, _, window, cx| this.run(Action::SoundLink, window, cx)),
                    ),
            )
            .child(
                lit_button("stop-sounds", playing, p)
                    .child(icon(
                        "icons/stop.svg",
                        px(13.0),
                        if playing { p.on_warm } else { p.text_secondary },
                    ))
                    .when(!compact, |el| el.child("Stop all"))
                    .on_click(
                        cx.listener(|this, _, window, cx| this.run(Action::StopSounds, window, cx)),
                    ),
            )
            .when(self.importing > 0, |el| {
                el.child(text(
                    format!("Adding {}…", self.importing),
                    12.0,
                    p.text_secondary,
                ))
            });
        let volume = self.slider(ValueId::BoardVolume, cx, p);
        let right = div()
            .flex()
            .min_w_0()
            .items_center()
            .gap_2()
            .when(compact, |el| el.flex_1())
            .child(icon("icons/speaker.svg", px(15.0), p.text_secondary))
            .child(if compact {
                volume.flex_1().min_w(px(60.0))
            } else {
                volume.w(px(130.0))
            })
            .child(self.value_chip(&ValueId::BoardVolume, 12.0, cx, p))
            .map(|el| {
                if compact {
                    el.child(
                        self.picker("board-view", MenuKind::BoardView, None, VIEWS[view], cx, p)
                            .flex_none(),
                    )
                } else {
                    el.child(
                        icon_button("sort", "icons/sort.svg", p.text_secondary, p).on_click(
                            cx.listener(|this, _, window, cx| {
                                this.run(Action::SortSounds, window, cx)
                            }),
                        ),
                    )
                    .child(self.choices(
                        "pad-size",
                        &VIEWS,
                        Some(view),
                        cx,
                        p,
                        |this, choice| {
                            this.prefs.set("SoundboardView", json!(VIEWS[choice]));
                        },
                    ))
                }
            });

        let clips = self.board.clips.clone();
        let mut pads = div().flex().flex_wrap().gap_2();
        for (index, clip) in clips.iter().enumerate() {
            pads = pads.child(self.render_pad(index, clip, view, cx, p));
        }
        let empty = clips.is_empty();
        let editor = self
            .selected_clip
            .clone()
            .and_then(|clip| self.render_sound_editor(&clip, cx, p));
        div()
            .id("soundboard")
            .relative()
            .child(self.track("board"))
            .size_full()
            .px_3()
            .pb_2()
            .flex()
            .flex_col()
            .gap_3()
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(p.accent.opacity(0.10)))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.import_sounds(paths.paths().to_vec(), cx);
            }))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .justify_between()
                    .gap_2()
                    .child(left)
                    .child(right),
            )
            .child(
                self.scrolling("pads", |el| {
                    el.map(|el| {
                        if empty {
                            el.flex()
                                .flex_col()
                                .items_center()
                                .justify_center()
                                .gap_2()
                                .child(icon("icons/grid.svg", px(30.0), p.text_tertiary))
                                .child(text(
                                    "Drop audio or video files here",
                                    14.0,
                                    p.text_secondary,
                                ))
                                .child(
                                    quiet("empty-link", p)
                                        .px_3()
                                        .child(icon("icons/link.svg", px(14.0), p.accent))
                                        .child(text("Get one from a link", 13.0, p.accent))
                                        .gap_2()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.run(Action::SoundLink, window, cx);
                                        })),
                                )
                        } else {
                            el.child(pads)
                        }
                    })
                })
                .flex_1(),
            )
            .children(editor)
    }

    /// The file with a sound's picture, while it is there.
    fn picture_of(&self, clip: &SoundClip) -> Option<PathBuf> {
        self.board.picture_of(clip)
    }

    fn render_pad(
        &mut self,
        index: usize,
        clip: &SoundClip,
        view: usize,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> impl IntoElement + use<> {
        let list = view == 3;
        let (least, height) = if dense() {
            [(104.0, 36.0), (130.0, 58.0), (190.0, 100.0), (230.0, 32.0)][view]
        } else {
            [(130.0, 62.0), (168.0, 96.0), (226.0, 140.0), (290.0, 46.0)][view]
        };
        // One line: only the name.
        let single = !list && height < 50.0;
        // As many as fit, sharing the width evenly.
        let across = self
            .anchors
            .borrow()
            .get("board")
            .map_or(least, |b| dp(b.size.width) - 24.0);
        // Longer rows than four across only leave space between name and length.
        let most = if list { 4.0 } else { f32::MAX };
        let columns = ((across + 8.0) / (least + 8.0)).floor().clamp(1.0, most);
        let width = ((across + 8.0) / columns - 8.0).floor();
        let progress = self
            .playing
            .iter()
            .find(|s| s.id == clip.id)
            .map(|s| s.progress.clamp(0.0, 1.0));
        let colors = clip
            .color
            .as_deref()
            .and_then(|name| PAD_COLORS.iter().find(|c| c.0.eq_ignore_ascii_case(name)));
        let picture = self.picture_of(clip);
        // A row has it beside its name, any other pad behind it.
        let beside = picture.clone().filter(|_| list);
        let image = picture.filter(|_| !list);
        // White text reads on every pad colour and over the darkened picture.
        let tinted = image.is_some() || colors.is_some();
        let ink = if tinted {
            rgb(0xFFFFFF).into()
        } else {
            p.text_primary
        };
        let faint = if tinted {
            gpui::rgba(0xFFFFFFB8).into()
        } else {
            p.text_tertiary
        };
        let anchor = format!("pad {}", clip.id);
        let typing = self.typing(&EditTarget::ClipName(clip.id.clone()));
        let (play, menu, menu_anchor, right, right_anchor) = (
            clip.id.clone(),
            clip.id.clone(),
            anchor.clone(),
            clip.id.clone(),
            anchor.clone(),
        );
        let (ghost, dropped) = (clip.name.clone(), clip.id.clone());
        let pictured = clip.id.clone();
        let action = hotkeys::pad(&clip.id);
        let capturing = self.capturing.as_ref() == Some(&action);
        let hotkey = if capturing {
            Some("Press keys…".to_owned())
        } else {
            self.hotkey(&action)
        };
        let group = format!("pad-group-{index}");
        let open = self.menu.as_ref().is_some_and(|m| m.anchor == anchor);
        let name = match typing {
            Some(line) => Self::typed_line(line, 13.0, p)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
            None => title(clip.name.clone(), if view == 2 { 15.0 } else { 13.0 }, p)
                .text_color(ink)
                .truncate(),
        };
        div()
            .id(id(anchor.clone()))
            .group(group.clone())
            .relative()
            .overflow_hidden()
            .flex_none()
            .h(px(height))
            .w(px(width))
            .rounded(px(12.0))
            .bg(match colors {
                Some((_, fill, _)) => rgb(*fill).into(),
                _ => p.card_bg,
            })
            .cursor_pointer()
            .hover(move |s| s.opacity(0.88))
            .active(move |s| s.opacity(0.72))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.play_sound(&play);
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, window, cx| {
                    this.open_menu(MenuKind::Clip(right.clone()), &right_anchor, window);
                    cx.notify();
                }),
            )
            .on_drag(DraggedSound(index), move |_, at: Point<Pixels>, _, cx| {
                cx.new(|_| Ghost(ghost.clone().into(), p, at))
            })
            .drag_over::<DraggedSound>(move |s, _, _, _| s.bg(p.accent.opacity(0.3)))
            .on_drop(cx.listener(move |this, from: &DraggedSound, _, cx| {
                if from.0 == index {
                    // GPUI calls it a drag after two pixels. Let go on itself,
                    // it was a click with an unsteady hand.
                    this.play_sound(&dropped);
                } else if from.0 < this.board.clips.len() {
                    let clip = this.board.clips.remove(from.0);
                    this.board
                        .clips
                        .insert(index.min(this.board.clips.len()), clip);
                    this.board.save();
                }
                cx.notify();
            }))
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(p.accent.opacity(0.3)))
            .on_drop(cx.listener(move |this, paths: &ExternalPaths, _, cx| {
                this.drop_on_pad(&pictured, paths.paths(), cx);
                cx.notify();
            }))
            .when_some(image, |el, image| {
                el.child(
                    img(image)
                        .absolute()
                        .inset_0()
                        .size_full()
                        .object_fit(ObjectFit::Cover)
                        .rounded(px(12.0)),
                )
                // Dark where the words are, clear between them.
                .children([(180.0, true), (0.0, false)].map(|(angle, upper)| {
                    let dark = |alpha: f32| gpui::black().opacity(alpha);
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .h(relative(0.5))
                        .map(|el| {
                            if upper {
                                el.top_0().rounded_t(px(12.0))
                            } else {
                                el.bottom_0().rounded_b(px(12.0))
                            }
                        })
                        .bg(linear_gradient(
                            angle,
                            linear_color_stop(dark(0.78), 0.0),
                            linear_color_stop(dark(0.22), 1.0),
                        ))
                }))
            })
            .when_some(progress, |el, progress| {
                let sweep: Hsla = if tinted {
                    gpui::rgba(0xFFFFFF38).into()
                } else {
                    p.accent.opacity(0.28)
                };
                // One shape as large as the pad, coloured up to here, keeps the pad's corners.
                el.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(12.0))
                        .bg(linear_gradient(
                            90.0,
                            linear_color_stop(sweep, progress),
                            linear_color_stop(sweep.opacity(0.0), progress + 0.001),
                        )),
                )
            })
            .child(
                div()
                    .relative()
                    .size_full()
                    .map(|el| {
                        if single {
                            el.px_2()
                        } else {
                            el.px_3().when(!list, |el| el.py_2())
                        }
                    })
                    .flex()
                    .map(|el| {
                        if list || single {
                            el.items_center().gap_3()
                        } else {
                            el.flex_col().justify_between()
                        }
                    })
                    .children(beside.map(|picture| {
                        let side = px(height - 12.0);
                        img(picture)
                            .size(side)
                            .flex_none()
                            .ml(px(-6.0))
                            .object_fit(ObjectFit::Cover)
                            .rounded(px(7.0))
                    }))
                    // A row leaves room for the "···" that comes up under the pointer.
                    .child(
                        div()
                            .min_w_0()
                            .when(list, |el| el.flex_1().pr(px(28.0)))
                            .child(name),
                    )
                    .when(!single || capturing, |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap_2()
                                .when(progress.is_some(), |el| {
                                    el.child(icon("icons/stop.svg", px(11.0), ink))
                                })
                                .children(hotkey.map(|keys| text(keys, 11.0, faint)))
                                .when(!capturing, |el| {
                                    el.child(text(seconds(clip.length_ms()), 11.0, faint))
                                }),
                        )
                    }),
            )
            .child(
                div()
                    .absolute()
                    .right(px(4.0))
                    .map(|el| {
                        if single {
                            el.top(px((height - 28.0) / 2.0))
                                .bg(p.dialog_bg)
                                .rounded(px(8.0))
                        } else if list {
                            el.top(px((height - 28.0) / 2.0))
                                .mr(px(if progress.is_some() { 67.0 } else { 48.0 }))
                        } else {
                            el.bottom(px(3.0))
                        }
                    })
                    .when(!open, |el| {
                        el.opacity(0.0).group_hover(group, |s| s.opacity(1.0))
                    })
                    .child(
                        icon_button(id(format!("{anchor} menu")), "icons/more.svg", ink, p)
                            .relative()
                            .size(px(28.0))
                            .child(self.track(anchor))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, window: &mut Window, cx| {
                                cx.stop_propagation();
                                this.open_menu(MenuKind::Clip(menu.clone()), &menu_anchor, window);
                                cx.notify();
                            })),
                    ),
            )
    }

    fn render_sound_editor(
        &mut self,
        clip_id: &str,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> Option<AnyElement> {
        let clip = self.board.clip(clip_id)?.clone();
        let playing = self.playing.iter().any(|s| s.id == clip.id);
        let (play, reset, cut, choose, again) = (
            clip.id.clone(),
            clip.id.clone(),
            clip.id.clone(),
            clip.id.clone(),
            clip.id.clone(),
        );
        let keep = self.keep_full_track();
        let trimmed = clip.length_ms() < clip.duration_ms - 1.0;
        let hint = move |says: &'static str| {
            move |_: &mut Window, cx: &mut gpui::App| cx.new(|_| Tip(says.into(), p)).into()
        };
        let picture = hover_button("clip-picture", p.button_hover_bg)
            .size(px(44.0))
            .flex_none()
            .rounded(px(10.0))
            .overflow_hidden()
            .bg(p.button_bg)
            .map(|el| match self.picture_of(&clip) {
                Some(picture) => el.child(
                    img(picture)
                        .size_full()
                        .object_fit(ObjectFit::Cover)
                        .rounded(px(10.0)),
                ),
                None => el.child(icon("icons/image.svg", px(17.0), p.text_secondary)),
            })
            .tooltip(hint("Choose a picture"))
            .on_click(cx.listener(move |this, _, _, cx| this.choose_picture(choose.clone(), cx)));
        let volume = ValueId::ClipVolume(clip.id.clone());
        let time = |app: &Self, label: &'static str, value: ValueId, cx: &mut Context<Self>| {
            div()
                .flex()
                .items_center()
                .child(text(label, 12.0, p.text_secondary))
                .child(app.value_chip(&value, 12.5, cx, p))
        };
        let head = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_3()
            .child(
                accent_button("play-clip", p)
                    .px_0()
                    .size(px(44.0))
                    .rounded(px(12.0))
                    .child(icon(
                        if playing {
                            "icons/stop.svg"
                        } else {
                            "icons/play.svg"
                        },
                        px(17.0),
                        p.on_accent,
                    ))
                    .tooltip(hint("Hear the part that plays"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.preview_clip(&play);
                        cx.notify();
                    })),
            )
            .child(picture)
            .child(
                div()
                    .flex_1()
                    .min_w(px(110.0))
                    .child(title(clip.name.clone(), 14.0, p).truncate())
                    .child(text(
                        format!(
                            "{} of {}",
                            seconds(clip.length_ms()),
                            seconds(clip.duration_ms)
                        ),
                        11.5,
                        p.text_secondary,
                    )),
            )
            .child(time(self, "Start", ValueId::ClipStart(clip.id.clone()), cx))
            .child(time(self, "End", ValueId::ClipEnd(clip.id.clone()), cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(icon("icons/speaker.svg", px(15.0), p.text_secondary))
                    .child(self.slider(volume.clone(), cx, p).w(px(110.0)))
                    .child(self.value_chip(&volume, 12.0, cx, p)),
            )
            .child(
                div()
                    .flex()
                    .when(trimmed && !keep, |el| {
                        el.child(
                            icon_button("cut-clip", "icons/scissors.svg", p.text_secondary, p)
                                .tooltip(hint("Keep only this part, for good"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.cut_clip(&cut, cx);
                                    cx.notify();
                                })),
                        )
                    })
                    .when(trimmed, |el| {
                        el.child(
                            icon_button("reset-trim", "icons/reset.svg", p.text_secondary, p)
                                .tooltip(hint("Play all of it again"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.trim(&reset, false, 0.0);
                                    this.trim(&reset, true, 1.0);
                                    cx.notify();
                                })),
                        )
                    })
                    .child(
                        icon_button("close-clip", "icons/close.svg", p.text_secondary, p).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.selected_clip = None;
                                cx.notify();
                            }),
                        ),
                    ),
            );
        Some(
            card(p)
                .flex_none()
                .p_3()
                .flex()
                .flex_col()
                .gap_3()
                .child(head)
                .child(self.render_wave(&clip, cx, p))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(self.switch("keep-track", keep, cx, p, |this, on| {
                            this.set_keep_full_track(on);
                        }))
                        .child(text(
                            "Keep the full track to cut more sounds later",
                            12.5,
                            p.text_secondary,
                        ))
                        .child(div().flex_1())
                        .when(keep, |el| {
                            el.child(
                                button("another-sound", p)
                                    .child(icon("icons/plus.svg", px(13.0), p.accent))
                                    .child("Make another sound")
                                    .tooltip(hint(
                                        "Another pad from this track, to trim differently",
                                    ))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.duplicate_clip(&again, cx);
                                        cx.notify();
                                    })),
                            )
                        })
                        .when(!keep && trimmed, |el| {
                            el.child(text(
                                "The scissors keep only this part, for good.",
                                12.0,
                                p.text_tertiary,
                            ))
                        }),
                )
                .into_any_element(),
        )
    }

    /// The wave of a sound, with the ends of the part that plays.
    fn render_wave(
        &self,
        clip: &SoundClip,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> gpui::Stateful<gpui::Div> {
        let peaks = self.waves.get(&clip.id).cloned();
        let waiting = peaks.is_none();
        let length = clip.duration_ms.max(1.0);
        let (from, to) = self.wave_view;
        // Of what shows: 0 at the left, 1 at the right.
        let place = move |ms: f64| ((ms / length - from) / (to - from)) as f32;
        let (start, end) = (place(clip.start_ms), place(clip.end()));
        let progress = self
            .playing
            .iter()
            .find(|s| s.id == clip.id)
            .map(|s| start + (end - start) * s.progress);
        let press = clip.id.clone();
        let label = |ms: f64| {
            text(seconds(ms), 10.0, p.text_tertiary)
                .absolute()
                .bottom(px(2.0))
        };
        div()
            .id("wave-area")
            .relative()
            .w_full()
            .h(px(if self.compact { 72.0 } else { 104.0 }))
            .rounded(px(10.0))
            .bg(p.screen_bg)
            .overflow_hidden()
            .cursor_ew_resize()
            .child(self.track("wave"))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, _| {
                        let (width, height) = (dp(bounds.size.width), dp(bounds.size.height));
                        let middle = (height - 14.0) / 2.0;
                        let count = (width / BAR.0).max(1.0) as usize;
                        let block = |x: f32, y: f32, wide: f32, tall: f32| {
                            let at = point(bounds.origin.x + px(x), bounds.origin.y + px(y));
                            gpui::Bounds::new(at, size(px(wide), px(tall)))
                        };
                        let (left, right) = (start.max(0.0) * width, end.min(1.0) * width);
                        if right > left {
                            let part = block(left, 0.0, right - left, height);
                            // Round where the display is.
                            let round = |is_end: bool| px(if is_end { 10.0 } else { 0.0 });
                            let (first, last) = (round(left <= 0.0), round(right >= width));
                            let corners = gpui::Corners {
                                top_left: first,
                                bottom_left: first,
                                top_right: last,
                                bottom_right: last,
                            };
                            let tint = p.accent.opacity(0.10);
                            window.paint_quad(fill(part, tint).corner_radii(corners));
                        }
                        let peaks = peaks.unwrap_or_default();
                        // A quiet sound is drawn as high as a loud one.
                        let loudest = peaks.iter().copied().fold(0.02, f32::max);
                        let bars = bars(&peaks, (from, to), count);
                        for (i, peak) in bars.into_iter().enumerate() {
                            let x = i as f32 * BAR.0;
                            let inside = x + BAR.0 / 2.0 >= left && x + BAR.0 / 2.0 <= right;
                            let tall = (peak / loudest * (middle - 4.0) * 2.0).max(1.5);
                            window.paint_quad(fill(
                                block(x, middle - tall / 2.0, BAR.1, tall),
                                if inside { p.accent } else { p.rail },
                            ));
                        }
                        for at in [start, end] {
                            if (-0.001..=1.001).contains(&at) {
                                let x = (at * width - 1.5).clamp(0.0, width - 3.0);
                                window.paint_quad(fill(block(x, 0.0, 3.0, height), p.text_primary));
                                // A grip that is seen, whichever end it is.
                                let grip = (at * width - 5.0).clamp(0.0, width - 10.0);
                                window.paint_quad(
                                    fill(block(grip, middle - 11.0, 10.0, 22.0), p.text_primary)
                                        .corner_radii(px(4.0)),
                                );
                            }
                        }
                        if let Some(at) = progress.filter(|at| (0.0..=1.0).contains(at)) {
                            window.paint_quad(fill(block(at * width, 0.0, 2.0, height), p.monitor));
                        }
                        if to - from < 0.999 {
                            // Which part of the whole shows.
                            let part = block(
                                from as f32 * width,
                                height - 3.0,
                                ((to - from) as f32 * width).max(8.0),
                                3.0,
                            );
                            window.paint_quad(fill(part, p.text_tertiary));
                        }
                    },
                )
                .size_full(),
            )
            .child(label(from * length).left(px(6.0)))
            .child(label(to * length).right(px(6.0)))
            .when(waiting, |el| {
                el.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(text("Reading the sound…", 12.0, p.text_tertiary)),
                )
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    let Some(at) = this.wave_share(event.position) else {
                        return;
                    };
                    let (from, to) = this.wave_view;
                    let shown = ((at - from) / (to - from)) as f32;
                    // The nearer end follows the pointer.
                    let last = (shown - end).abs() < (shown - start).abs();
                    this.trim(&press, last, at);
                    this.drag = Some(Drag::Trim {
                        clip: press.clone(),
                        end: last,
                    });
                    cx.notify();
                }),
            )
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, _, cx| {
                cx.stop_propagation();
                this.wheel_wave(length, event);
                cx.notify();
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_closer_look_keeps_what_is_under_the_pointer() {
        let near = |a: (f64, f64), b: (f64, f64)| {
            assert!(
                (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9,
                "{a:?} {b:?}"
            );
        };
        near(zoomed((0.0, 1.0), 0.5, 2.0, 0.01), (0.25, 0.75));
        near(zoomed((0.0, 1.0), 0.0, 4.0, 0.01), (0.0, 0.25));
        // Back out it never shows more than all of it.
        near(zoomed((0.25, 0.75), 0.9, 0.1, 0.01), (0.0, 1.0));
        near(zoomed((0.0, 1.0), 1.0, 1e6, 0.1), (0.9, 1.0));
        // A sound shorter than the closest look.
        near(zoomed((0.0, 1.0), 0.5, 2.0, 5.0), (0.0, 1.0));
    }

    #[test]
    fn bars_show_the_loudest_of_their_part() {
        let mut peaks = vec![0.1; 1000];
        peaks[505] = 0.9;
        let all = bars(&peaks, (0.0, 1.0), 10);
        assert_eq!((all[5], all[4]), (0.9, 0.1));
        assert_eq!(bars(&peaks, (0.5, 0.51), 10)[5], 0.9);
        // More bars than there are points, and nothing to show yet.
        assert_eq!(bars(&peaks, (0.0, 0.001), 40), [0.1; 40]);
        assert_eq!(bars(&[], (0.0, 1.0), 3), [0.0; 3]);
    }
}
