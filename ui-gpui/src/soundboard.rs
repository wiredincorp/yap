//! The Soundboard page: pads that play into the mix, and an editor for the
//! chosen sound's name, volume and trim.

use std::path::PathBuf;

use gpui::{
    AnyElement, ClickEvent, Context, ExternalPaths, Hsla, MouseButton, ObjectFit,
    PathPromptOptions, Pixels, Point, Window, canvas, div, fill, img, linear_color_stop,
    linear_gradient, point, prelude::*, rgb, size,
};
use serde_json::{Value, json};

use crate::app::{Drag, EditTarget, Ghost, YapApp};
use crate::hotkeys;
use crate::icons::icon;
use crate::menu::{Action, MenuKind};
use crate::scale::{dense, dp, px};
use crate::store::{MAX_SOUNDS, PAD_COLORS, SOUND_EXTENSIONS, SoundClip, import_sound, wave_peaks};
use crate::theme::Palette;
use crate::ui::{accent_button, button, card, icon_button, id, lit_button, text, title};
use crate::values::ValueId;

pub const VIEWS: [&str; 4] = ["Small", "Medium", "Large", "List"];
const WAVE_BARS: usize = 220;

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

impl YapApp {
    pub fn play_sound(&mut self, clip: &str) {
        if !self.is_running() {
            self.say("Start audio to play sounds.");
            return;
        }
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

    pub fn edit_sound(&mut self, clip: &str) {
        self.selected_clip = Some(clip.to_owned());
        if let Some(sound) = self
            .board
            .clip(clip)
            .filter(|_| !self.waves.contains_key(clip))
        {
            let peaks = wave_peaks(&self.board.path_of(sound), WAVE_BARS);
            self.waves.insert(clip.to_owned(), peaks);
        }
    }

    /// Moves an end of the part that plays to `at`, a share of the whole sound.
    pub fn trim(&mut self, clip: &str, end: bool, at: f64) {
        const SHORTEST: f64 = 50.0;
        if let Some(clip) = self.board.clip_mut(clip) {
            let ms = at * clip.duration_ms;
            if end {
                let ms = ms.max(clip.start_ms + SHORTEST).min(clip.duration_ms);
                clip.end_ms = (ms < clip.duration_ms - 1.0).then_some(ms);
            } else {
                clip.start_ms = ms.min(clip.end() - SHORTEST).max(0.0);
            }
            self.save_board = true;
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
        if sounds.is_empty() {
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
                        } else {
                            el.child(pads)
                        }
                    })
                })
                .flex_1(),
            )
            .children(editor)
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
        let image = clip
            .image
            .as_ref()
            .filter(|_| !list)
            .map(|file| self.board.folder.join(file))
            .filter(|f| f.is_file());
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
            .when_some(image, |el, image| {
                el.child(
                    img(image)
                        .absolute()
                        .inset_0()
                        .size_full()
                        .object_fit(ObjectFit::Cover)
                        .rounded(px(12.0)),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(12.0))
                        .bg(gpui::rgba(0x00000066)),
                )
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
        let peaks = self.waves.get(clip_id).cloned().unwrap_or_default();
        let share = |ms: f64| (ms / clip.duration_ms.max(1.0)) as f32;
        let (start, end) = (share(clip.start_ms), share(clip.end()));
        let progress = self
            .playing
            .iter()
            .find(|s| s.id == clip.id)
            .map(|s| start + (end - start) * s.progress);
        let (press, play, reset) = (clip.id.clone(), clip.id.clone(), clip.id.clone());
        let playing = progress.is_some();
        let wave = div()
            .id("wave-area")
            .relative()
            .flex_1()
            .min_w(px(220.0))
            .h(px(64.0))
            .rounded(px(10.0))
            .bg(p.track_bg)
            .overflow_hidden()
            .cursor_ew_resize()
            .child(self.track("wave"))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        let width = dp(bounds.size.width);
                        let height = dp(bounds.size.height);
                        let step = width / peaks.len().max(1) as f32;
                        for (i, peak) in peaks.iter().enumerate() {
                            let at = i as f32 / peaks.len() as f32;
                            let inside = at >= start && at <= end;
                            let bar = (peak * (height - 10.0)).max(2.0);
                            window.paint_quad(fill(
                                gpui::Bounds::new(
                                    point(
                                        bounds.origin.x + px(i as f32 * step),
                                        bounds.origin.y + px((height - bar) / 2.0),
                                    ),
                                    size(px((step - 1.0).max(1.0)), px(bar)),
                                ),
                                if inside { p.accent } else { p.rail },
                            ));
                        }
                        for (at, wide, color) in [
                            (Some(start), 4.0, p.text_primary),
                            (Some(end), 4.0, p.text_primary),
                            (progress, 2.0, p.monitor),
                        ] {
                            if let Some(at) = at {
                                let x = (at * width).clamp(0.0, width - wide);
                                window.paint_quad(fill(
                                    gpui::Bounds::new(
                                        point(bounds.origin.x + px(x), bounds.origin.y),
                                        size(px(wide), bounds.size.height),
                                    ),
                                    color,
                                ));
                            }
                        }
                    },
                )
                .size_full(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    let Some(bounds) = this.anchors.borrow().get("wave").copied() else {
                        return;
                    };
                    let at =
                        dp(event.position.x - bounds.origin.x) / dp(bounds.size.width).max(1.0);
                    // The nearer end follows the pointer.
                    let last = (at - end).abs() < (at - start).abs();
                    this.trim(&press, last, f64::from(at.clamp(0.0, 1.0)));
                    this.drag = Some(Drag::Trim {
                        clip: press.clone(),
                        end: last,
                    });
                    cx.notify();
                }),
            );
        let volume = ValueId::ClipVolume(clip.id.clone());
        Some(
            card(p)
                .flex_none()
                .p_3()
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
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.play_sound(&play);
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .w(px(150.0))
                        .min_w_0()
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
                .child(wave)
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
                    icon_button("reset-trim", "icons/reset.svg", p.text_secondary, p).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.trim(&reset, false, 0.0);
                            this.trim(&reset, true, 1.0);
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    icon_button("close-clip", "icons/close.svg", p.text_secondary, p).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.selected_clip = None;
                            cx.notify();
                        }),
                    ),
                )
                .into_any_element(),
        )
    }
}
