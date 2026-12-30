//! The Settings pages.

use std::sync::LazyLock;

use gpui::{
    AnyElement, ClipboardItem, Context, Div, ExternalPaths, FontWeight, MouseButton, SharedString,
    Window, div, prelude::*, rgb,
};
use serde_json::{Value, json};

use crate::app::{SettingsTab, YapApp};
use crate::icons::icon;
use crate::ipc::engine_path;
use crate::levels::LevelStyle;
use crate::menu::MenuKind;
use crate::motion;
use crate::scale::{DENSITIES, SCALES, px};
use crate::store::scan_plugins;
use crate::theme::{BackdropKind, Palette, TINTS};
use crate::themes::OWN;
use crate::ui::{accent_button, button, card, quiet, source_link, text, title};
use crate::update::{Note, RELEASES, SHOWN_VERSION, Stage, VERSION, whats_new};
use crate::values::ValueId;

pub const CHANGELOG: &str = include_str!("../../CHANGELOG.md");
const THEMES: [&str; 3] = ["System", "Light", "Dark"];
/// Extra buffering for the Custom engine: shorter is quicker, longer rides
/// out a busy computer.
const MARGINS: [(f32, &str); 4] = [(1.0, "1 ms"), (3.0, "3 ms"), (6.0, "6 ms"), (12.0, "12 ms")];

/// The work of others in yap, or that it gets from the web.
const CREDITS: [(&str, &str, &str); 9] = [
    (
        "GPUI",
        "draws the window",
        "https://github.com/zed-industries/zed",
    ),
    (
        "DeepFilterNet",
        "removes noise",
        "https://github.com/Rikorose/DeepFilterNet",
    ),
    (
        "RNNoise",
        "removes noise at once",
        "https://github.com/xiph/rnnoise",
    ),
    (
        "nnnoiseless",
        "RNNoise in Rust",
        "https://github.com/jneem/nnnoiseless",
    ),
    (
        "vst3-rs",
        "runs VST3 plugins",
        "https://github.com/coupler-rs/vst3-rs",
    ),
    (
        "AutoEq",
        "headphone tunings",
        "https://github.com/jaakkopasanen/AutoEq",
    ),
    ("yt-dlp", "sounds from links", crate::links::HOME),
    (
        "Open VSX",
        "themes",
        "https://github.com/eclipse-openvsx/openvsx",
    ),
    ("VB-CABLE", "virtual cable", "https://vb-audio.com/Cable/"),
];

fn render_credits(p: Palette) -> Div {
    let every = CREDITS.iter().map(|&(name, does, page)| {
        div()
            .flex()
            .items_center()
            .child(source_link(name, page.into(), p))
            .child(text(does, 11.5, p.text_tertiary))
    });
    card(p)
        .flex_none()
        .p_4()
        .flex()
        .flex_col()
        .gap_2()
        .child(title("Made with", 14.5, p))
        .child(
            div()
                .flex()
                .flex_wrap()
                .ml(px(-6.0))
                .gap_x_3()
                .gap_y_1()
                .children(every),
        )
}

fn section(name: &'static str, p: Palette) -> Div {
    card(p)
        .flex_none()
        .p_4()
        .flex()
        .flex_col()
        .gap_1()
        .child(title(name, 14.5, p).pb_1())
}

/// A setting: its name and what it does on the left, its control on the right.
fn row(
    name: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    control: impl IntoElement,
    p: Palette,
) -> Div {
    let detail = detail.into();
    div()
        .min_h(px(48.0))
        .py_1()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            div()
                .flex_1()
                .min_w(px(180.0))
                .child(text(name, 13.0, p.text_primary))
                .when(!detail.is_empty(), |el| {
                    el.child(text(detail, 11.5, p.text_secondary))
                }),
        )
        .child(control)
}

impl YapApp {
    pub fn render_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> AnyElement {
        let page = match self.settings_tab {
            SettingsTab::Appearance => self.render_appearance(cx, p),
            SettingsTab::Audio => self.render_audio_settings(cx, p),
            SettingsTab::Hotkeys => self.render_hotkeys(window, cx, p),
            // It fills the window, and scrolls by itself.
            SettingsTab::Plugins => return self.render_library(cx, p),
            SettingsTab::About => self.render_about(cx, p),
        };
        self.scrolling("settings", |el| {
            el.px_3().pb_3().child(
                div()
                    .w_full()
                    .max_w(px(760.0))
                    .mx_auto()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(page),
            )
        })
        .into_any_element()
    }

    fn render_appearance(&mut self, cx: &mut Context<Self>, p: Palette) -> AnyElement {
        let theme = THEMES.iter().position(|t| *t == self.theme_choice);
        let modes = self.choices("theme", &THEMES, theme, cx, p, |this, choice| {
            this.set_theme_choice(THEMES[choice]);
        });
        let themes = self.render_themes(cx, p);
        let tools = self.render_theme_tools(cx, p);
        // The tint is for yap's own theme; others bring their colours.
        let tinted = self.theme().id == OWN;
        let size = SCALES.iter().position(|s| *s == self.scale_choice());
        let labels = SCALES.map(|percent| format!("{percent}%"));
        let sizes = self.choices("size", &labels, size, cx, p, |this, choice| {
            this.set_scale(SCALES[choice]);
        });
        let density = self
            .prefs
            .text("Lists")
            .and_then(|chosen| DENSITIES.iter().position(|d| *d == chosen))
            .unwrap_or(0);
        let densities = self.choices("lists", &DENSITIES, Some(density), cx, p, |this, choice| {
            this.prefs.set("Lists", json!(DENSITIES[choice]));
        });
        let styles = LevelStyle::ALL.map(LevelStyle::label);
        let style = LevelStyle::ALL
            .iter()
            .position(|s| *s == self.level_style());
        let levels = self.choices("levels", &styles, style, cx, p, |this, choice| {
            this.set_level_style(LevelStyle::ALL[choice]);
        });
        let kinds = BackdropKind::ALL.map(BackdropKind::label);
        let kind = BackdropKind::ALL.iter().position(|k| *k == self.backdrop);
        let backgrounds = self.choices("background", &kinds, kind, cx, p, |this, choice| {
            this.backdrop = BackdropKind::ALL[choice];
            this.prefs.set("Background", json!(this.backdrop.label()));
        });
        let mut swatches = div().flex().flex_wrap().gap_1();
        for (name, color) in TINTS {
            let on = self.tint.rgb == color;
            swatches = swatches.child(
                div()
                    .id(name)
                    .size(px(34.0))
                    .rounded(px(10.0))
                    .bg(rgb(color))
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.85))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(on, |el| {
                        el.child(icon("icons/check.svg", px(17.0), rgb(0xFFFFFF).into()))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.tint.rgb = color;
                        this.prefs.set("Tint", json!(format!("#{color:06X}")));
                        cx.notify();
                    })),
            );
        }
        let strength = div()
            .flex()
            .items_center()
            .gap_1()
            .child(self.slider(ValueId::TintStrength, cx, p).w(px(190.0)))
            .child(self.value_chip(&ValueId::TintStrength, 12.0, cx, p));
        let look = section("Theme", p)
            .gap_3()
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(p.accent.opacity(0.10)))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.import_themes(paths.paths());
                cx.notify();
            }))
            .child(row(
                "Light or dark",
                "Each has a theme of its own. System follows Windows.",
                modes,
                p,
            ))
            .when(tinted, |el| {
                el.child(row("Tint", "", swatches, p))
                    .child(row("Tint strength", "", strength, p))
            })
            .child(tools)
            .child(
                div()
                    .relative()
                    .w_full()
                    .child(self.track("themes"))
                    .child(themes),
            );
        let pages = section("Pages", p)
            .child(text(
                "Turn off what you don't use. It comes back the way you left it.",
                11.5,
                p.text_secondary,
            ))
            .child(self.render_page_switches(cx, p));
        let vocal = self.has_vocal_pack();
        let vocal = self.switch("vocal", vocal, cx, p, Self::set_vocal_pack);
        let features = section("Features", p).child(row(
            "Vocal effects",
            "Tune, reverb, delay, doubler, saturation and the vocal chains. Hidden, the ones you already use keep working.",
            vocal,
            p,
        ))
        .child(row(
            "Use yap in another app",
            "Let Claude, ChatGPT or another AI app you use help with your sound (MCP).",
            self.agent_button(cx, p),
            p,
        ));
        let moves = motion::on();
        let moves = self.switch("animations", moves, cx, p, |this, on| {
            this.prefs.set(motion::SETTING, json!(on));
        });
        let window = section("Window", p)
            // The title bar and backdrop belong to Windows; tell it once chosen.
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|_, _, window, cx| {
                    cx.on_next_frame(window, |this, window, cx| {
                        this.apply_theme(window);
                        cx.notify();
                    });
                }),
            )
            .child(row(
                "Interface size",
                "Ctrl + and Ctrl − change it too.",
                sizes,
                p,
            ))
            .child(row(
                "Lists",
                "Compact fits more on screen. Automatic turns it on in a small window.",
                densities,
                p,
            ))
            .child(row(
                "Background",
                "Acrylic blurs what is behind yap. Mica takes on your wallpaper.",
                backgrounds,
                p,
            ))
            .child(row(
                "Animations",
                "Pages, lists and wheels move into place. Follows Windows until you change it.",
                moves,
                p,
            ))
            .child(row(
                "Levels",
                "Right-click the bar at the bottom to change what is in it, and drag its parts to move them.",
                levels,
                p,
            ))
            ;
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(pages)
            .child(features)
            .child(look)
            .child(window)
            .into_any_element()
    }

    fn render_audio_settings(&mut self, cx: &mut Context<Self>, p: Palette) -> AnyElement {
        let settings = self.audio.settings.clone();
        let input = self.device_name("capture", settings.capture_device_id.as_deref());
        let output = self.device_name("render", settings.render_device_id.as_deref());
        let monitor = self.device_name("render", settings.monitor_device_id.as_deref());
        const CHANNELS: [(&str, &str); 3] =
            [("Mono", "mono"), ("Mix both", "mix"), ("Stereo", "stereo")];
        const TAPS: [(&str, &str); 3] = [
            ("Everything", "fullChain"),
            ("Lower delay", "skipSlow"),
            ("Mic only", "micOnly"),
        ];
        const BUFFERS: [(&str, &str); 3] = [
            ("Quickest", "lowest"),
            ("Balanced", "balanced"),
            ("Safest", "safe"),
        ];
        let find =
            |options: &[(&str, &str)], value: &str| options.iter().position(|(_, v)| *v == value);
        let level = div()
            .flex()
            .items_center()
            .gap_1()
            .child(self.slider(ValueId::InputGain, cx, p).w(px(180.0)))
            .child(self.value_chip(&ValueId::InputGain, 12.0, cx, p));
        let channels = self.choices(
            "channels",
            &CHANNELS.map(|c| c.0),
            find(&CHANNELS, &settings.input_channels),
            cx,
            p,
            |this, choice| this.configure(json!({ "inputChannels": CHANNELS[choice].1 })),
        );
        let lock = self.switch("gain-lock", settings.gain_lock, cx, p, |this, on| {
            this.configure(json!({ "gainLock": on }));
        });
        let listen = self.switch("monitor", settings.monitor_enabled, cx, p, |this, _| {
            this.toggle_monitor()
        });
        let warns = self.warns_about_routing();
        let warn = self.switch("routing", warns, cx, p, |this, on| {
            this.warn_about_routing(on);
        });
        let taps = self.choices(
            "tap",
            &TAPS.map(|c| c.0),
            find(&TAPS, &settings.monitor_tap),
            cx,
            p,
            |this, choice| {
                this.configure(json!({ "monitorTap": TAPS[choice].1 }));
            },
        );
        // Only an interface with a driver of its own can do this.
        let capture = self.audio.streams.as_ref().map(|s| s.capture.clone());
        let capture = capture.unwrap_or_default();
        let direct = (settings.monitor_direct || capture.asio_driver.is_some()).then(|| {
            let on = settings.monitor_direct;
            let switch = self.switch("monitor-direct", on, cx, p, |this, on| {
                this.play_monitor_directly(on);
            });
            let words = match (&capture.direct_refused, on) {
                (Some(reason), true) => {
                    format!("Windows plays it for now: {reason}.")
                }
                _ => "Skips Windows, for the lowest delay. Effects on what you hear don't apply to your voice."
                    .to_owned(),
            };
            row("Straight through your interface", words, switch, p)
        });
        let custom = settings.engine_preset == "custom";
        let preset = self.choices(
            "engine",
            &["Automatic", "Custom"],
            Some(usize::from(custom)),
            cx,
            p,
            |this, choice| {
                this.configure(
                    json!({ "enginePreset": if choice == 1 { "custom" } else { "auto" } }),
                );
            },
        );
        let buffer = self.choices(
            "asio-buffer",
            &BUFFERS.map(|c| c.0),
            find(&BUFFERS, &settings.asio_buffer),
            cx,
            p,
            |this, choice| this.configure(json!({ "asioBuffer": BUFFERS[choice].1 })),
        );
        let mut engine = section("Speed and stability", p).child(row(
            "Engine",
            "Automatic picks the quickest path that your devices keep up with.",
            preset,
            p,
        ));
        if custom {
            let asio = self.switch("asio", settings.asio, cx, p, |this, on| {
                this.configure(json!({ "asio": on }))
            });
            let periods = self.switch("low-latency", settings.low_latency, cx, p, |this, on| {
                this.configure(json!({ "lowLatency": on }));
            });
            let margin = MARGINS
                .iter()
                .position(|(ms, _)| (ms - settings.margin_ms).abs() < 0.05);
            let margins = self.choices(
                "margin",
                &MARGINS.map(|m| m.1),
                margin,
                cx,
                p,
                |this, choice| {
                    this.configure(json!({ "marginMs": MARGINS[choice].0 }));
                },
            );
            engine = engine
                .child(row(
                    "Use ASIO",
                    "Your interface's own driver, when it is quicker.",
                    asio,
                    p,
                ))
                .child(row(
                    "Short Windows buffers",
                    "Turn off if sound breaks up without ASIO.",
                    periods,
                    p,
                ))
                .child(row(
                    "Safety margin",
                    "More rides out a busy computer, and adds that much delay.",
                    margins,
                    p,
                ));
        }
        engine = engine.child(row(
            "ASIO buffer",
            "Pick Safest if you hear crackling.",
            buffer,
            p,
        ));
        let mut page = div().flex().flex_col().gap_3();
        if let Some(streams) = &self.audio.streams {
            let driver = streams
                .capture
                .asio_driver
                .as_ref()
                .map_or(String::new(), |d| format!(" · ASIO: {d}"));
            page = page.child(
                card(p)
                    .flex_none()
                    .px_4()
                    .py_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(text(
                        format!(
                            "Running at {:.1} kHz · {:.1} ms delay{driver}",
                            streams.sample_rate as f32 / 1000.0,
                            self.meters.latency_ms
                        ),
                        12.5,
                        p.text_primary,
                    )),
            );
        }
        let level_check = self.render_level_check(cx, p);
        let sound_check = self.render_sound_check(cx, p);
        page.child(
            section("Check your sound", p)
                .gap_3()
                .child(level_check)
                .child(sound_check),
        )
        .child(
            section("Microphone", p)
                .child(row(
                    "Input",
                    "",
                    self.picker("set-input", MenuKind::Input, None, input, cx, p)
                        .w(px(300.0)),
                    p,
                ))
                .child(row("Input level", "", level, p))
                .child(row(
                    "Channels",
                    "Mono suits a microphone on one input.",
                    channels,
                    p,
                ))
                .child(row(
                    "Keep my level steady",
                    "Undoes changes other apps make to the Windows mic level.",
                    lock,
                    p,
                )),
        )
        .child(
            section("Output", p)
                .child(row(
                    "Play to",
                    "Pick a virtual mic to be heard in other apps.",
                    self.picker("set-output", MenuKind::Output, None, output, cx, p)
                        .w(px(300.0)),
                    p,
                ))
                .child(row("Listen to yourself", "", listen, p))
                .child(row(
                    "Listen on",
                    "",
                    self.picker("set-monitor", MenuKind::MonitorDevice, None, monitor, cx, p)
                        .w(px(300.0)),
                    p,
                ))
                .child(row(
                    "What you hear",
                    "Lower delay skips the effects that add the most.",
                    taps,
                    p,
                ))
                .children(direct)
                .child(row(
                    "Warn about echo",
                    "When people in a call can hear themselves or your PC. Turning it on brings back warnings you said never to.",
                    warn,
                    p,
                )),
        )
        .child(section("Soundboard", p).child(row(
            "Keep the full track",
            "Sounds trimmed from a download keep the whole track, so they can be trimmed again and cut into more sounds. Off keeps only the part that plays, with the scissors in the trim editor.",
            self.switch("keep-track-setting", self.keep_full_track(), cx, p, |this, on| {
                this.set_keep_full_track(on);
            }),
            p,
        )))
        .child(engine)
        .into_any_element()
    }

    pub fn scan(&mut self) {
        let Some(engine) = engine_path() else {
            self.say("yap's engine is missing.");
            return;
        };
        {
            let mut scan = self.scan.lock().unwrap();
            if scan.running {
                return;
            }
            scan.running = true;
            scan.message = "Looking for plugins…".into();
        }
        let (state, extra) = (
            self.scan.clone(),
            self.prefs
                .text("PluginPaths")
                .unwrap_or_default()
                .to_owned(),
        );
        std::thread::spawn(move || {
            let result = scan_plugins(&engine, &extra, |message| {
                state.lock().unwrap().message = message
            });
            let mut state = state.lock().unwrap();
            state.message = match result {
                Ok(count) => format!("Found {count} effects."),
                Err(error) => error,
            };
            state.running = false;
            state.finished = true;
        });
    }

    pub fn set_plugin_paths(&mut self, change: impl FnOnce(&mut Vec<String>)) {
        let mut paths: Vec<String> = self
            .prefs
            .text("PluginPaths")
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect();
        change(&mut paths);
        self.prefs.set("PluginPaths", json!(paths.join("\n")));
        self.scan();
    }

    fn copy_diagnostics(&mut self, cx: &mut Context<Self>) {
        let answer = self.engine.call_async("diagnostics.report", json!({}));
        let wait = cx
            .background_executor()
            .spawn(async move { answer.recv_timeout(std::time::Duration::from_secs(10)) });
        cx.spawn(async move |this, cx| {
            let result = wait.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(value)) => {
                        let report = value
                            .get("text")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned();
                        cx.write_to_clipboard(ClipboardItem::new_string(report));
                        this.say("Copied. Paste it into a bug report.");
                    }
                    Ok(Err(error)) => this.say(error),
                    Err(_) => this.say("The engine did not answer."),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_updates(&mut self, cx: &mut Context<Self>, p: Palette) -> Div {
        let stage = self.updater.stage();
        let (status, detail, ink) = match &stage {
            Stage::Idle => (
                "Not checked yet".to_owned(),
                String::new(),
                p.text_secondary,
            ),
            Stage::Checking => ("Checking…".into(), String::new(), p.text_secondary),
            Stage::UpToDate if !self.updater.pre_releases && VERSION.contains('-') => (
                "Up to date".into(),
                "You have a pre-release; no newer stable version is out".into(),
                p.accent,
            ),
            Stage::UpToDate => ("Up to date".into(), String::new(), p.accent),
            Stage::Downloading(version) => (
                format!("Downloading {version}…"),
                String::new(),
                p.text_primary,
            ),
            Stage::Ready(version, _) => (
                format!("{version} is ready"),
                "Your mic cuts out while yap restarts".into(),
                p.accent,
            ),
            Stage::Available(version) => (
                format!("{version} is out"),
                "This copy was not installed, so update it by hand".into(),
                p.accent,
            ),
            Stage::Failed(error) => ("Could not check for updates".into(), error.clone(), p.amber),
        };
        let label = match &stage {
            Stage::Checking | Stage::Downloading(_) => None,
            Stage::Ready(..) => Some("Restart to update"),
            Stage::Available(_) => Some("Open downloads"),
            _ => Some("Check now"),
        };
        let news = matches!(stage, Stage::Ready(..) | Stage::Available(_));
        let action = label.map(|label| {
            let button = if news { accent_button } else { button };
            button("check-updates", p)
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if news {
                        this.update_now(cx);
                    } else {
                        this.updater.check();
                    }
                    cx.notify();
                }))
        });
        let automatic = self.switch("auto-update", self.updater.automatic, cx, p, |this, on| {
            this.updater.automatic = on;
            this.prefs.set("AutoUpdate", json!(on));
        });
        let channel = usize::from(self.updater.pre_releases);
        let channels = self.choices(
            "channel",
            &["Stable", "Pre-release"],
            Some(channel),
            cx,
            p,
            |this, choice| {
                this.prefs.set(
                    "UpdateChannel",
                    json!(if choice == 1 { "PreRelease" } else { "Stable" }),
                );
                this.updater.set_channel(choice == 1);
            },
        );
        let automatic_detail = if self.updater.installed {
            "Downloads new versions for you"
        } else {
            "Tells you about new versions"
        };
        section("Updates", p)
            .child(
                div()
                    .min_h(px(48.0))
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(text(status, 13.0, ink).font_weight(FontWeight::SEMIBOLD))
                            .when(!detail.is_empty(), |el| {
                                el.child(text(detail, 11.5, p.text_secondary))
                            }),
                    )
                    .children(action),
            )
            .child(row("Automatic", automatic_detail, automatic, p))
            .child(row(
                "Channel",
                "Pre-release gets new features first, and may break",
                channels,
                p,
            ))
    }

    fn render_about(&mut self, cx: &mut Context<Self>, p: Palette) -> AnyElement {
        let engine = self.engine_info.as_ref().map(|info| info.version.clone());
        // Two versions only matter when they differ.
        let version = match engine {
            Some(engine) if engine != VERSION => format!("Version {VERSION} · engine {engine}"),
            Some(_) => format!("Version {SHOWN_VERSION}"),
            None => format!("Version {SHOWN_VERSION} · engine not running"),
        };
        let link = |key: &'static str, glyph: &'static str, label: &'static str| {
            quiet(key, p)
                .px_3()
                .gap_2()
                .child(icon(glyph, px(14.0), p.text_secondary))
                .child(text(label, 12.5, p.text_primary))
        };
        let hero = div()
            .flex_none()
            .pt_4()
            .pb_3()
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .size(px(88.0))
                    .rounded(px(24.0))
                    .bg(p.accent)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("icons/yap-mark.svg", px(80.0), p.on_accent)),
            )
            .child(title("yap", 34.0, p).pt_2())
            .child(text(version, 12.5, p.text_secondary))
            .child(
                div()
                    .flex()
                    .items_center()
                    .pt_1()
                    .child(text("forthesound, a", 12.5, p.text_secondary))
                    .child(
                        div()
                            .id("wired-in")
                            .px_1()
                            .rounded(px(5.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(p.quiet_hover_bg))
                            .child(
                                text("wired-in", 12.5, p.accent).font_weight(FontWeight::SEMIBOLD),
                            )
                            .on_click(|_, _, cx| cx.open_url("https://wiredin.dev")),
                    )
                    .child(text("project", 12.5, p.text_secondary)),
            )
            .child(
                div()
                    .pt_3()
                    .flex()
                    .flex_wrap()
                    .justify_center()
                    .gap_1()
                    .child(
                        link("releases", "icons/popout.svg", "All releases")
                            .on_click(|_, _, cx| cx.open_url(RELEASES)),
                    )
                    .child(
                        link("source", "icons/popout.svg", "Source code")
                            .on_click(|_, _, cx| cx.open_url("https://github.com/wiredincorp/yap")),
                    )
                    .child(
                        link("report", "icons/popout.svg", "Report a problem").on_click(
                            |_, _, cx| cx.open_url("https://github.com/wiredincorp/yap/issues"),
                        ),
                    )
                    .child(
                        link("guide", "icons/sparkle.svg", "Setup guide").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.open_guide(0);
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        link("diagnostics", "icons/copy.svg", "Copy diagnostics")
                            .on_click(cx.listener(|this, _, _, cx| this.copy_diagnostics(cx))),
                    ),
            );
        static NOTES: LazyLock<(String, Vec<Note>)> = LazyLock::new(|| whats_new(CHANGELOG));
        let (named, notes) = &*NOTES;
        let mut news = card(p)
            .flex_none()
            .p_4()
            .flex()
            .flex_col()
            .gap_2()
            .child(title(format!("New in {named}"), 14.5, p));
        for note in notes {
            news = news.child(match note {
                Note::Heading(name) => text(name.clone(), 12.0, p.accent)
                    .font_weight(FontWeight::SEMIBOLD)
                    .pt_2(),
                Note::Change(name, rest, links) => div()
                    .when(!name.is_empty(), |el| {
                        el.child(title(name.clone(), 13.0, p))
                    })
                    .child(text(rest.clone(), 12.0, p.text_secondary))
                    .when(!links.is_empty(), |el| {
                        let links = links
                            .iter()
                            .map(|(says, page)| source_link(says.clone(), page.clone(), p));
                        el.child(div().flex().flex_wrap().ml(px(-6.0)).children(links))
                    }),
            });
        }
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(hero)
            .child(self.render_updates(cx, p))
            .child(news)
            .child(render_credits(p))
            .child(div().flex().justify_center().py_2().child(text(
                "2026 · MIT / Apache-2.0",
                11.5,
                p.text_tertiary,
            )))
            .into_any_element()
    }
}
