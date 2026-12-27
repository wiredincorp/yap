//! The dialog that connects another app to yap through `yap-mcp`, in three
//! steps: the app, what it may do, and what to open or paste. It changes no
//! other program.

use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{
    AnyElement, ClipboardItem, Context, Div, FontWeight, MouseButton, Window, div, prelude::*,
    relative,
};
use serde_json::{Value, json};

use crate::agent_setup::{CLIENTS, snippet};
use crate::app::YapApp;
use crate::icons::icon;
use crate::scale::{dp, px};
use crate::store::{data_folder, write_atomic};
use crate::theme::{Palette, take_keyboard};
use crate::ui::{accent_button, button, hover_button, icon_button, id, source_link, text, title};
use crate::update::RELEASES;

const GUIDE: &str = "https://github.com/wiredincorp/yap/blob/main/docs/MCP.md";
const STEPS: [&str; 3] = ["App", "Access", "Connect"];

/// How an app gets to yap.
#[derive(Clone, Copy, PartialEq)]
enum Way {
    /// A web app, through the address of `yap-mcp serve`. Its page can be
    /// opened with the address filled in, or the address is copied first.
    Web { page: &'static str, fills: bool },
    /// A program on this PC, which starts yap-mcp itself. By its name in
    /// `yap-mcp setup`.
    Here(&'static str),
}

struct Client {
    name: &'static str,
    icon: &'static str,
    way: Way,
    steps: &'static [&'static str],
}

/// The web apps and what `yap-mcp setup` knows.
const APPS: [Client; CLIENTS.len() + 3] = [
    Client {
        name: "Claude",
        icon: "services/claude.svg",
        way: Way::Web {
            page: "https://claude.ai/customize/connectors?modal=add-custom-connector&connectorName=yap&connectorUrl=",
            fills: true,
        },
        steps: &[
            "Open Claude with the button. The name and address are filled in.",
            "Choose Add, then Connect.",
            "Claude shows a number. Pick the same one in the window that opens on this PC.",
        ],
    },
    Client {
        name: "ChatGPT",
        icon: "services/chatgpt.svg",
        way: Way::Web {
            page: "https://chatgpt.com/plugins",
            fills: false,
        },
        steps: &[
            "Open ChatGPT with the button, then + and Add custom MCP server.",
            "Paste the address and choose OAuth.",
            "ChatGPT shows a number. Pick the same one in the window that opens on this PC.",
        ],
    },
    Client {
        name: "Muse",
        icon: "services/muse.svg",
        way: Way::Web {
            page: "https://muse.ai/",
            fills: false,
        },
        steps: &[
            "Open Muse with the button. The address is copied.",
            "Ask it to add a custom MCP connector, and paste the address.",
            "Muse shows a number. Pick the same one in the window that opens on this PC.",
            "This is new and was not tried with Muse yet, so it may not connect.",
        ],
    },
    Client {
        name: "Claude Code",
        icon: "services/claude-code.svg",
        way: Way::Here("claude-code"),
        steps: &[],
    },
    Client {
        name: "Claude Desktop",
        icon: "services/claude.svg",
        way: Way::Here("claude-desktop"),
        steps: &[],
    },
    Client {
        name: "Codex",
        icon: "services/codex.svg",
        way: Way::Here("codex"),
        steps: &[],
    },
    Client {
        name: "Cursor",
        icon: "services/cursor.svg",
        way: Way::Here("cursor"),
        steps: &[],
    },
    Client {
        name: "VS Code",
        icon: "services/vscode.svg",
        way: Way::Here("vscode"),
        steps: &[],
    },
    Client {
        name: "Another app",
        icon: "services/mcp.svg",
        way: Way::Here("other"),
        steps: &[],
    },
];

/// The rule for changes in yap-mcp's `mcp.json`, and what it means.
const ACCESS: [(&str, &str, &str); 3] = [
    (
        "ask",
        "Ask me first",
        "It looks and suggests. A window asks you before anything changes.",
    ),
    (
        "deny",
        "Only look",
        "It looks and suggests, and can't change anything.",
    ),
    (
        "allow",
        "Change without asking",
        "It changes effects, presets and levels by itself. You can undo it.",
    ),
];

pub struct AgentPage {
    step: usize,
    app: Option<usize>,
    access: usize,
    program: Option<PathBuf>,
    web: Option<Web>,
    /// Whether the web address is answered here, once that is known.
    running: Option<bool>,
    /// What was copied last.
    copied: Option<String>,
    problem: Option<String>,
}

/// The address `yap-mcp serve` was last started with.
#[derive(Debug, PartialEq)]
struct Web {
    address: String,
    port: u16,
}

fn read_web(text: &str) -> Option<Web> {
    let value: Value = serde_json::from_str(text).ok()?;
    let address = value["address"].as_str()?;
    address.starts_with("https://").then(|| Web {
        address: address.to_owned(),
        port: value["port"]
            .as_u64()
            .and_then(|port| port.try_into().ok())
            .unwrap_or(0),
    })
}

/// Next to yap, or in a folder of its own.
pub fn find_program() -> Option<PathBuf> {
    let beside = std::env::current_exe()
        .ok()
        .map(|yap| yap.with_file_name("yap-mcp.exe"));
    let own = std::env::var_os("LOCALAPPDATA")
        .map(|local| PathBuf::from(local).join("Programs/yap-mcp/yap-mcp.exe"));
    [beside, own]
        .into_iter()
        .flatten()
        .find(|path| path.is_file())
        // One kind of slash, since it is pasted elsewhere.
        .map(|path| path.components().collect())
}

/// What starts the web address again, in a terminal.
fn serve_command(program: &Path, web: &Web) -> String {
    format!(
        "& \"{}\" serve {} --port {}",
        program.display(),
        web.address,
        web.port
    )
}

/// For the end of a link.
fn encoded(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' => {
                char::from(byte).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

fn policy_file() -> PathBuf {
    data_folder().join("mcp/mcp.json")
}

/// Which of [`ACCESS`] the permissions say. Without a file yap-mcp asks.
fn access_in(policy: &str) -> usize {
    let value: Value = serde_json::from_str(policy).unwrap_or_default();
    let rule = value["edit"].as_str().unwrap_or("ask");
    ACCESS.iter().position(|a| a.0 == rule).unwrap_or(0)
}

/// The permissions with another rule for changes, and all else as it was.
fn with_access(policy: Option<&str>, access: usize) -> Result<String, String> {
    let broken = || "yap-mcp's permissions file can't be read, so it was left alone.".to_owned();
    let mut value: Value = match policy {
        Some(text) => serde_json::from_str(text).map_err(|_| broken())?,
        None => json!({}),
    };
    value
        .as_object_mut()
        .ok_or_else(broken)?
        .insert("edit".into(), json!(ACCESS[access].0));
    Ok(format!("{value:#}"))
}

fn save_access(access: usize) -> Result<(), String> {
    let old = match std::fs::read_to_string(policy_file()) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.to_string()),
    };
    let new = with_access(old.as_deref(), access)?;
    write_atomic(&policy_file(), &new).map_err(|error| error.to_string())
}

impl YapApp {
    pub fn open_agent_page(&mut self, window: &Window, cx: &mut Context<Self>) {
        take_keyboard(window);
        self.edit = None;
        let web = std::fs::read_to_string(data_folder().join("mcp/web.json"))
            .ok()
            .and_then(|text| read_web(&text));
        if let Some(port) = web.as_ref().map(|web| web.port) {
            let look = cx.background_executor().spawn(async move {
                let here = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
                TcpStream::connect_timeout(&here, Duration::from_millis(500)).is_ok()
            });
            cx.spawn(async move |this, cx| {
                let running = look.await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(page) = &mut this.agent_page {
                        page.running = Some(running);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        self.agent_page = Some(AgentPage {
            step: 0,
            app: None,
            access: std::fs::read_to_string(policy_file()).map_or(0, |policy| access_in(&policy)),
            program: find_program(),
            web,
            running: None,
            copied: None,
            problem: None,
        });
    }

    fn next_agent_step(&mut self) {
        let Some(page) = &mut self.agent_page else {
            return;
        };
        page.problem = None;
        match page.step {
            0 if page.app.is_none() => {}
            1 => match save_access(page.access) {
                Ok(()) => page.step = 2,
                Err(problem) => page.problem = Some(problem),
            },
            2 => self.agent_page = None,
            _ => page.step += 1,
        }
    }

    fn copy_for_agent(&mut self, content: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(content.clone()));
        if let Some(page) = &mut self.agent_page {
            page.copied = Some(content);
        }
        cx.notify();
    }

    /// Text to paste elsewhere, and a button that copies it.
    fn render_paste(
        &self,
        key: &'static str,
        content: String,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> Div {
        let copied = self
            .agent_page
            .as_ref()
            .is_some_and(|page| page.copied.as_ref() == Some(&content));
        div()
            .p_1()
            .pl_3()
            .rounded(px(10.0))
            .bg(p.track_bg)
            .flex()
            .items_start()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .py(px(7.0))
                    .font_family("Consolas")
                    .child(text(content.clone(), 12.5, p.text_primary)),
            )
            .child(
                button(key, p)
                    .child(if copied { "Copied" } else { "Copy" })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.copy_for_agent(content.clone(), cx);
                    })),
            )
    }

    /// One thing to choose, with a check while it is.
    fn agent_choice(
        &self,
        key: String,
        logo: Option<&'static str>,
        name: &'static str,
        detail: &'static str,
        on: bool,
        p: Palette,
    ) -> gpui::Stateful<Div> {
        hover_button(id(key), p.quiet_hover_bg)
            .px_3()
            .rounded(px(10.0))
            .justify_between()
            .gap_2()
            .when(on, |el| el.bg(p.track_bg))
            .children(logo.map(|logo| icon(logo, px(18.0), p.text_primary)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        text(name, 13.0, p.text_primary)
                            .when(on, |el| el.font_weight(FontWeight::SEMIBOLD)),
                    )
                    .when(!detail.is_empty(), |el| {
                        el.child(text(detail, 11.5, p.text_secondary))
                    }),
            )
            .child(div().size(px(14.0)).flex_none().when(on, |el| {
                el.child(icon("icons/check.svg", px(14.0), p.accent))
            }))
    }

    fn render_agent_apps(&self, page: &AgentPage, cx: &mut Context<Self>, p: Palette) -> Div {
        let group = |name: &'static str, web: bool, cx: &mut Context<Self>| {
            let apps = APPS
                .iter()
                .enumerate()
                .filter(move |(_, app)| matches!(app.way, Way::Web { .. }) == web);
            let mut cells = div().flex().flex_wrap();
            for (index, app) in apps {
                cells = cells.child(
                    div().w(relative(1.0 / 3.0)).p(px(2.0)).child(
                        self.agent_choice(
                            format!("agent {index}"),
                            Some(app.icon),
                            app.name,
                            "",
                            page.app == Some(index),
                            p,
                        )
                        .w_full()
                        .h(px(40.0))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(page) = &mut this.agent_page {
                                page.app = Some(index);
                            }
                            cx.notify();
                        })),
                    ),
                );
            }
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(text(name, 12.0, p.text_secondary))
                .child(cells.mx(px(-2.0)))
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(group("In a browser or on your phone", true, cx))
            .child(group("On this PC", false, cx))
    }

    fn render_agent_access(&self, page: &AgentPage, cx: &mut Context<Self>, p: Palette) -> Div {
        let mut list = div().flex().flex_col().gap_1();
        for (index, (_, name, detail)) in ACCESS.into_iter().enumerate() {
            list = list.child(
                self.agent_choice(
                    format!("access {index}"),
                    None,
                    name,
                    detail,
                    page.access == index,
                    p,
                )
                .w_full()
                .h(px(52.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(page) = &mut this.agent_page {
                        page.access = index;
                    }
                    cx.notify();
                })),
            );
        }
        list.child(
            text(
                "This counts for every app you connect. What others could hear, such as playing a \
                 sound or unmuting you, is off unless you turn it on, and then asks every time.",
                12.0,
                p.text_tertiary,
            )
            .pt_1(),
        )
    }

    fn render_agent_connect(&self, page: &AgentPage, cx: &mut Context<Self>, p: Palette) -> Div {
        let column = div().flex().flex_col().gap_3();
        let Some((app, program)) = page
            .app
            .map(|index| &APPS[index])
            .zip(page.program.as_ref())
        else {
            return column;
        };
        let (page_link, fills) = match app.way {
            Way::Here(client) => {
                let Some((place, content)) = snippet(client, program) else {
                    return column;
                };
                return column
                    .child(text(format!("{place}:"), 13.0, p.text_secondary))
                    .child(self.render_paste("copy-agent", content, cx, p));
            }
            Way::Web { page, fills } => (page, fills),
        };
        let Some(web) = &page.web else {
            return column
                .child(text(
                    format!(
                        "{} runs on the web, so it needs a web address that leads to this PC. You \
                         set that up once. The apps under \"On this PC\" need none.",
                        app.name
                    ),
                    13.0,
                    p.text_secondary,
                ))
                .child(
                    div()
                        .flex()
                        .child(source_link("How to set it up", GUIDE.into(), p)),
                );
        };
        let address = format!("{}/mcp", web.address);
        let (label, link) = if fills {
            (
                format!("Open in {}", app.name),
                format!("{page_link}{}", encoded(&address)),
            )
        } else {
            (
                format!("Copy address and open {}", app.name),
                page_link.to_owned(),
            )
        };
        let copy = (!fills).then(|| address.clone());
        let steps = app.steps.iter().enumerate().map(|(index, step)| {
            div()
                .flex()
                .gap_2()
                .child(text(format!("{}", index + 1), 13.0, p.text_tertiary).w(px(12.0)))
                .child(text(*step, 13.0, p.text_secondary).flex_1().min_w_0())
        });
        let stopped = page.running == Some(false);
        column
            .when(stopped, |el| {
                el.child(text(
                    "The address isn't answered right now. First run this in PowerShell and leave \
                     it open:",
                    13.0,
                    p.amber,
                ))
                .child(self.render_paste(
                    "copy-serve",
                    serve_command(program, web),
                    cx,
                    p,
                ))
            })
            .child(
                div().flex().child(
                    accent_button("open-agent", p)
                        .child(label)
                        .child(icon("icons/popout.svg", px(13.0), p.on_accent))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(address) = &copy {
                                this.copy_for_agent(address.clone(), cx);
                            }
                            cx.open_url(&link);
                        })),
                ),
            )
            .child(div().flex().flex_col().gap_1().children(steps))
            .child(self.render_paste("copy-address", address, cx, p))
    }

    pub fn render_agent_page(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> Option<AnyElement> {
        let page = self.agent_page.as_ref()?;
        let there = page.program.is_some();
        let step = page.step;
        let body = match step {
            _ if !there => div()
                .flex()
                .flex_col()
                .gap_3()
                .child(text(
                    "This needs a small extra, yap-mcp, which isn't on this PC. Run yap's setup \
                     again and tick \"Let AI apps help with your sound\".",
                    13.0,
                    p.text_secondary,
                ))
                .child(
                    div()
                        .flex()
                        .child(source_link("Get yap's setup", RELEASES.into(), p)),
                ),
            0 => self.render_agent_apps(page, cx, p),
            1 => self.render_agent_access(page, cx, p),
            _ => self.render_agent_connect(page, cx, p),
        };
        let mut steps = div().flex().items_center().gap_1();
        for (index, name) in STEPS.into_iter().enumerate() {
            let color = if index == step {
                p.accent
            } else {
                p.text_tertiary
            };
            steps = steps
                .when(index > 0, |el| {
                    el.child(icon("icons/chevron-right.svg", px(11.0), p.text_tertiary))
                })
                .child(
                    div()
                        .id(name)
                        .px_1()
                        .child(text(name, 12.0, color).font_weight(FontWeight::SEMIBOLD))
                        .when(index < step, |el| {
                            el.cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(page) = &mut this.agent_page {
                                        page.step = index;
                                    }
                                    cx.notify();
                                }))
                        }),
                );
        }
        let ready = page.app.is_some();
        let foot = div()
            .flex()
            .justify_end()
            .gap_2()
            .when(step > 0, |el| {
                el.child(button("agent-back", p).child("Back").on_click(cx.listener(
                    |this, _, _, cx| {
                        if let Some(page) = &mut this.agent_page {
                            page.step = page.step.saturating_sub(1);
                            page.problem = None;
                        }
                        cx.notify();
                    },
                )))
            })
            .child(
                accent_button("agent-next", p)
                    .when(!ready, |el| el.opacity(0.5))
                    .child(if step == 2 { "Done" } else { "Next" })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.next_agent_step();
                        cx.notify();
                    })),
            );
        let problem = page.problem.clone();
        let viewport = window.viewport_size();
        let width = (dp(viewport.width) - 24.0).min(560.0);
        let close = |this: &mut Self, cx: &mut Context<Self>| {
            this.agent_page = None;
            cx.notify();
        };
        Some(
            div()
                .id("agent-behind")
                .absolute()
                .inset_0()
                .occlude()
                .bg(p.scrim_bg)
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        close(this, cx);
                    }),
                )
                .child(
                    div()
                        .id("agent-page")
                        .w(px(width))
                        .max_h(px(dp(viewport.height) - 24.0))
                        .overflow_y_scroll()
                        .p_4()
                        .rounded(px(16.0))
                        .bg(p.dialog_bg)
                        .shadow_xl()
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(icon("icons/sparkle.svg", px(16.0), p.accent))
                                .child(title("Use yap in another app (MCP)", 15.0, p).flex_1())
                                .child(
                                    icon_button(
                                        "close-agent",
                                        "icons/close.svg",
                                        p.text_secondary,
                                        p,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| close(this, cx))),
                                ),
                        )
                        .when(there, |el| el.child(steps.ml(px(-4.0))))
                        .child(body)
                        .children(problem.map(|problem| text(problem, 12.5, p.amber)))
                        .when(there, |el| el.child(foot)),
                )
                .into_any_element(),
        )
    }

    /// Opens the dialog from Settings.
    pub fn agent_button(&self, cx: &mut Context<Self>, p: Palette) -> impl IntoElement + use<> {
        button("connect-agent", p)
            .child("Connect")
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_agent_page(window, cx);
                cx.notify();
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_web_address_is_read_as_yap_mcp_writes_it() {
        let web = read_web(r#"{"address":"https://mcp.example.com","port":7431}"#).unwrap();
        assert_eq!(
            serve_command(Path::new(r"C:\a b\yap-mcp.exe"), &web),
            r#"& "C:\a b\yap-mcp.exe" serve https://mcp.example.com --port 7431"#
        );
        assert_eq!(read_web(r#"{"address":"javascript:1","port":1}"#), None);
        assert_eq!(read_web("nonsense"), None);
    }

    #[test]
    fn a_link_carries_the_address() {
        assert_eq!(
            encoded("https://mcp.example.com/mcp"),
            "https%3A%2F%2Fmcp.example.com%2Fmcp"
        );
    }

    #[test]
    fn every_app_has_its_icon() {
        use gpui::AssetSource;
        for app in &APPS {
            let drawn = crate::icons::YapAssets.load(app.icon).unwrap();
            assert!(drawn.is_some(), "{}", app.icon);
        }
    }

    #[test]
    fn every_app_on_this_pc_has_something_to_paste() {
        for app in APPS {
            if let Way::Here(client) = app.way {
                assert!(snippet(client, Path::new("yap-mcp.exe")).is_some());
            }
        }
    }

    #[test]
    fn choosing_access_leaves_the_other_permissions_alone() {
        let old = r#"{"paused":true,"edit":"ask","tools":{"play_sound":"ask"}}"#;
        let new = with_access(Some(old), 2).unwrap();
        assert_eq!(access_in(&new), 2);
        let value: Value = serde_json::from_str(&new).unwrap();
        assert_eq!(value["paused"], true);
        assert_eq!(value["tools"]["play_sound"], "ask");
        assert_eq!(access_in(&with_access(None, 1).unwrap()), 1);
        assert_eq!(access_in("{}"), 0);
        assert!(with_access(Some("broken"), 0).is_err());
    }
}
