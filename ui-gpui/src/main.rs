#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod agent_page;
/// The same words `yap-mcp setup` prints.
#[path = "../../engine/mcp/src/setup.rs"]
mod agent_setup;
mod app;
mod app_icons;
mod autoeq;
mod backdrop;
mod cable_install;
mod cables;
mod chain_types;
mod community;
mod community_api;
mod community_page;
mod controls;
mod delay_card;
mod device_page;
mod effects;
mod eq_canvas;
mod eq_editor;
mod footer;
mod goxlr;
mod guide;
mod headphones;
mod hotkey_page;
mod hotkeys;
mod icons;
mod idle_apps;
mod instance;
mod ipc;
mod key_detector;
mod levels;
mod link_page;
mod links;
mod menu;
mod mixer;
mod mixes;
mod motion;
mod new_input;
mod open_vsx;
mod pages;
mod pictures;
mod plugin_host;
mod plugins;
mod preset_files;
mod presets;
mod requests;
mod routing;
mod rows;
mod scale;
mod scenes;
mod screens;
mod settings;
mod soundboard;
mod store;
mod strips;
mod theme;
mod theme_editor;
mod theme_page;
mod themes;
mod tune_editor;
mod tunings;
mod ui;
mod update;
mod values;
mod voice_page;
mod window_pipe;

use gpui::{
    App, Bounds, KeyBinding, TitlebarOptions, WindowBackgroundAppearance, WindowBounds,
    WindowOptions, prelude::*, px, size,
};
use gpui_platform::application;
use serde_json::json;

use crate::app::{
    CloseOverlay, Larger, Launch, MainTab, NormalSize, OpenSettings, SettingsTab, Smaller,
    TogglePalette, YapApp,
};
use crate::icons::YapAssets;
use crate::ipc::default_pipe_name;
use crate::scale::LEAST;
use crate::store::Prefs;
use crate::theme::ThemeMode;

/// What the command line asked for, and a window size for screenshots.
fn parse_args() -> (Launch, Option<(f32, f32)>, bool) {
    let mut launch = Launch {
        pipe: default_pipe_name(),
        engine: None,
        ephemeral: false,
        theme: None,
        theme_id: None,
        tab: MainTab::Mic,
        settings: None,
        guide: None,
        update: None,
        community: community_api::Backend::built_in(),
    };
    let mut window = None;
    let mut unseen = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--pipe" => {
                if let Some(pipe) = args.next() {
                    launch.pipe = if pipe.starts_with(r"\\.\pipe\") {
                        pipe
                    } else {
                        format!(r"\\.\pipe\{pipe}")
                    };
                }
            }
            "--engine" => launch.engine = args.next().map(Into::into),
            "--pretend-update" => {
                // "1.6.0", or "1.6.0@60" for 60% downloaded.
                launch.update = args.next().and_then(|text| {
                    let (version, done) = text
                        .split_once('@')
                        .map_or((text.as_str(), None), |(v, d)| (v, Some(d)));
                    Some((
                        update::Version::parse(version)?,
                        done.and_then(|d| d.parse::<f32>().ok()).map(|d| d / 100.0),
                    ))
                });
            }
            "--ephemeral" => launch.ephemeral = true,
            // For tests of what other programs may ask of it.
            "--unseen" => unseen = true,
            // Made-up community presets, or a service to test with. Without
            // either there are none, unless this copy was built with a service.
            "--community-demo" => launch.community = Some(community_api::Backend::Demo),
            "--community-api" => {
                let address = args.next().unwrap_or_default();
                match community_api::Address::parse(&address) {
                    Some(address) => {
                        launch.community = Some(community_api::Backend::Http(address));
                    }
                    None => eprintln!("--community-api takes https://… or http://127.0.0.1:port"),
                }
            }
            "--light" => launch.theme = Some(ThemeMode::Light),
            "--theme" => launch.theme_id = args.next(),
            "--dark" => launch.theme = Some(ThemeMode::Dark),
            "--size" => {
                window = args.next().and_then(|text| {
                    let (width, height) = text.split_once('x')?;
                    Some((width.parse().ok()?, height.parse().ok()?))
                });
            }
            "--guide" => launch.guide = args.next().and_then(|step| step.parse().ok()),
            "--tab" => {
                let name = args.next().unwrap_or_default().to_lowercase();
                if let Some(tab) = MainTab::ALL
                    .into_iter()
                    .find(|t| t.label().to_lowercase() == name)
                {
                    launch.tab = tab;
                } else if name == "community" {
                    launch.tab = MainTab::Community;
                }
                launch.settings = SettingsTab::ALL
                    .into_iter()
                    .find(|t| t.label().to_lowercase() == name)
                    .or((name == "settings").then_some(SettingsTab::Appearance));
            }
            _ => {}
        }
    }
    // The page has nothing to show without a service.
    if launch.tab == MainTab::Community && launch.community.is_none() {
        launch.tab = MainTab::Mic;
    }
    (launch, window, unseen)
}

fn main() {
    let (launch, window_size, unseen) = parse_args();
    if !instance::claim(&launch.pipe) {
        instance::show_other();
        return;
    }
    application()
        .with_assets(YapAssets)
        .run(move |cx: &mut App| {
            cx.bind_keys([
                KeyBinding::new("ctrl-k", TogglePalette, None),
                KeyBinding::new("ctrl-,", OpenSettings, None),
                KeyBinding::new("ctrl-=", Larger, None),
                KeyBinding::new("ctrl-+", Larger, None),
                KeyBinding::new("ctrl--", Smaller, None),
                KeyBinding::new("ctrl-0", NormalSize, None),
                KeyBinding::new("escape", CloseOverlay, None),
            ]);
            let prefs = Prefs::load(false);
            let saved = |key, fallback: f64| {
                prefs
                    .number(key)
                    .filter(|n| *n >= 300.0)
                    .unwrap_or(fallback) as f32
            };
            let (width, height) =
                window_size.unwrap_or((saved("Width", 1240.0), saved("Height", 790.0)));
            let bounds = Bounds::centered(None, size(px(width), px(height)), cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(LEAST.0), px(LEAST.1))),
                    window_background: WindowBackgroundAppearance::MicaBackdrop,
                    titlebar: Some(TitlebarOptions {
                        title: Some("yap".into()),
                        appears_transparent: true,
                        ..Default::default()
                    }),
                    focus: !unseen,
                    show: !unseen,
                    ..Default::default()
                },
                move |window, cx| {
                    let app = cx.new(|cx| YapApp::new(window, cx, launch));
                    let closing = app.clone();
                    window.on_window_should_close(cx, move |window, cx| {
                        if let WindowBounds::Windowed(bounds) = window.window_bounds() {
                            closing.update(cx, |app, cx| {
                                app.prefs
                                    .set("Width", json!(f32::from(bounds.size.width).round()));
                                app.close_popup(cx);
                                app.prefs
                                    .set("Height", json!(f32::from(bounds.size.height).round()));
                            });
                        }
                        // Destroying our window waits for the editor in it.
                        if plugin_host::editor_hangs(window) {
                            store::flush();
                            std::process::exit(0);
                        }
                        true
                    });
                    app
                },
            )
            .detach_and_log_err(cx);
            cx.on_app_quit(|_| {
                store::flush();
                async {}
            })
            .detach();
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            if !unseen {
                cx.activate(true);
            }
        });
}
