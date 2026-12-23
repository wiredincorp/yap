//! The dialog that gets a sound from a link, and yt-dlp, which does it, with
//! where to get it, keep it new and be rid of it.

use gpui::{AnyElement, Context, Div, MouseButton, Window, div, prelude::*, relative};

use crate::app::{Edit, EditTarget, MainTab, YapApp};
use crate::icons::icon;
use crate::links::{
    Fetching, HOME, Tool, fetch, find_tool, install, read_link, read_time, start_in, uninstall,
};
use crate::scale::{dp, px};
use crate::store::MAX_SOUNDS;
use crate::theme::{Palette, take_keyboard};
use crate::ui::{accent_button, button, icon_button, quiet, source_link, text, title};

#[derive(Default)]
pub struct LinkPage {
    pub link: String,
    /// Where a long one starts, as typed.
    pub from: String,
    tool: Option<Tool>,
    installing: bool,
    problem: Option<String>,
    fetching: Option<Fetching>,
}

impl LinkPage {
    pub fn is_busy(&self) -> bool {
        self.fetching.is_some()
    }

    /// Takes the link as far as it is typed, and the moment it points to.
    pub fn typed(&mut self, link: &str) {
        let before = start_in(&self.link).map(clock);
        if (self.from.is_empty() || Some(&self.from) == before.as_ref())
            && let Some(start) = start_in(link)
        {
            self.from = clock(start);
        }
        self.link = link.to_owned();
        self.problem = None;
    }
}

/// A time as "1:23".
fn clock(seconds: f64) -> String {
    let whole = seconds as u64;
    let (hours, minutes, seconds) = (whole / 3600, whole / 60 % 60, whole % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

impl YapApp {
    pub fn open_link_page(&mut self, window: &Window) {
        take_keyboard(window);
        self.show_tab(MainTab::Soundboard);
        // What was copied last stays out of sight until it is pasted.
        let page = LinkPage {
            tool: find_tool(),
            ..Default::default()
        };
        let ready = page.tool.is_some();
        self.link_page = Some(page);
        if ready {
            self.edit_link(EditTarget::LinkAddress);
        }
    }

    fn edit_link(&mut self, target: EditTarget) {
        let Some(page) = &self.link_page else { return };
        let text = if target == EditTarget::LinkStart {
            page.from.clone()
        } else {
            page.link.clone()
        };
        self.edit = Some(Edit {
            target,
            selected: !text.is_empty(),
            text,
        });
    }

    /// Closes the dialog, and ends what it is getting.
    pub fn close_link_page(&mut self) {
        if let Some(page) = self.link_page.take()
            && let Some(fetching) = page.fetching
        {
            fetching.cancel();
        }
        self.edit = None;
    }

    fn install_tool(&mut self, cx: &mut Context<Self>) {
        let Some(page) = &mut self.link_page else {
            return;
        };
        if std::mem::replace(&mut page.installing, true) {
            return;
        }
        page.problem = None;
        let work = cx.background_executor().spawn(async move { install() });
        cx.spawn(async move |this, cx| {
            let installed = work.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(page) = &mut this.link_page {
                    page.installing = false;
                    match installed {
                        Ok(tool) => {
                            page.tool = Some(tool);
                            if this.edit.is_none() {
                                this.edit_link(EditTarget::LinkAddress);
                            }
                        }
                        Err(problem) => page.problem = Some(problem),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn remove_tool(&mut self) {
        let removed = uninstall();
        if let Some(page) = &mut self.link_page {
            page.problem = removed.err();
            page.tool = find_tool();
        }
        self.edit = None;
    }

    /// Gets the sound of the link that was typed.
    pub fn fetch_link(&mut self, cx: &mut Context<Self>) {
        let room = MAX_SOUNDS > self.board.clips.len() + self.importing;
        let folder = self.board.folder.clone();
        let Some(page) = &mut self.link_page else {
            return;
        };
        let Some(tool) = page.tool.clone().filter(|_| !page.is_busy()) else {
            return;
        };
        let Some(link) = read_link(&page.link) else {
            page.problem = Some("Paste the link of a page with a video or a song.".into());
            return;
        };
        let from = match page.from.trim() {
            "" => Some(0.0),
            from => read_time(from),
        };
        let Some(from) = from else {
            page.problem = Some("Type the start as a time, such as 1:23.".into());
            return;
        };
        if !room {
            page.problem = Some(format!("The soundboard holds up to {MAX_SOUNDS} sounds."));
            return;
        }
        page.problem = None;
        let fetching = Fetching::default();
        page.fetching = Some(fetching.clone());
        let work = cx
            .background_executor()
            .spawn(async move { fetch(&tool, &link, from, &folder, &fetching) });
        cx.spawn(async move |this, cx| {
            let fetched = work.await;
            let _ = this.update(cx, |this, cx| {
                match fetched {
                    Ok(Some(clip)) => {
                        this.link_page = None;
                        this.edit = None;
                        let id = clip.id.clone();
                        this.board.clips.push(clip);
                        this.board.save();
                        this.edit_sound(&id, cx);
                        this.say("Added. Trim it to the part you want.");
                    }
                    Ok(None) => {}
                    Err(problem) => {
                        if let Some(page) = &mut this.link_page {
                            page.fetching = None;
                            page.problem = Some(problem);
                        } else {
                            this.say(problem);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn link_field(
        &self,
        target: EditTarget,
        value: &str,
        hint: &'static str,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> gpui::Stateful<Div> {
        let line = match self.typing(&target) {
            Some((typed, _)) if typed.is_empty() => {
                Self::typed_line((typed, false), 13.0, p).child(text(hint, 13.0, p.text_tertiary))
            }
            Some(line) => Self::typed_line(line, 13.0, p),
            None if value.is_empty() => text(hint, 13.0, p.text_tertiary),
            None => text(value.to_owned(), 13.0, p.text_primary),
        };
        let name = if target == EditTarget::LinkStart {
            "link-start"
        } else {
            "link-address"
        };
        div()
            .id(name)
            .h(px(38.0))
            .px_3()
            .rounded(px(10.0))
            .bg(p.button_bg)
            .cursor_text()
            .flex()
            .items_center()
            .overflow_hidden()
            .whitespace_nowrap()
            .child(line)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| {
                take_keyboard(window);
                this.edit_link(target.clone());
                cx.notify();
            }))
    }

    /// What the dialog says without yt-dlp.
    fn render_get_tool(&self, installing: bool, cx: &mut Context<Self>, p: Palette) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(text(
                "This needs yt-dlp, a free program by other people that gets the sound of videos \
                 and songs from most sites. yap downloads it from its GitHub page (24 MB), checks \
                 it, and keeps it in a folder of its own. You can remove it again here.",
                13.0,
                p.text_secondary,
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        accent_button("install-tool", p)
                            .when(installing, |el| el.opacity(0.6))
                            .child(if installing {
                                "Installing…"
                            } else {
                                "Install yt-dlp"
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.install_tool(cx);
                                cx.notify();
                            })),
                    )
                    .child(source_link("github.com/yt-dlp/yt-dlp", HOME.into(), p)),
            )
    }

    fn render_fetching(&self, fetching: &Fetching, cx: &mut Context<Self>, p: Palette) -> Div {
        let progress = fetching.progress();
        let says = match &progress.title {
            None => "Looking at the page…".to_owned(),
            Some(_) if progress.share >= 1.0 => "Adding it to the soundboard…".into(),
            Some(_) => format!("Getting it: {:.0}%", progress.share * 100.0),
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(title(progress.title.unwrap_or_default(), 13.5, p).truncate())
            .child(
                div().h(px(8.0)).rounded(px(4.0)).bg(p.rail).child(
                    div()
                        .h_full()
                        .w(relative(progress.share.max(0.02)))
                        .rounded(px(4.0))
                        .bg(p.accent),
                ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(text(says, 12.5, p.text_secondary))
                    .child(
                        button("cancel-link", p)
                            .child("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_link_page();
                                cx.notify();
                            })),
                    ),
            )
    }

    fn render_link_form(&self, page: &LinkPage, cx: &mut Context<Self>, p: Palette) -> Div {
        let ready = read_link(&page.link).is_some();
        let own = page.tool.as_ref().and_then(|tool| tool.installed.clone());
        let mut foot = div().flex().flex_wrap().items_center().gap_1();
        foot = match own {
            Some(version) => foot
                .child(source_link(format!("yt-dlp {version}"), HOME.into(), p))
                .child(
                    quiet("update-tool", p)
                        .h(px(26.0))
                        .px_2()
                        .child(text(
                            if page.installing {
                                "Updating…"
                            } else {
                                "Update"
                            },
                            11.5,
                            p.text_secondary,
                        ))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.install_tool(cx);
                            cx.notify();
                        })),
                )
                .child(
                    quiet("remove-tool", p)
                        .h(px(26.0))
                        .px_2()
                        .child(text("Remove", 11.5, p.text_secondary))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.remove_tool();
                            cx.notify();
                        })),
                ),
            None => foot
                .child(source_link("yt-dlp", HOME.into(), p))
                .child(text("The one on this PC", 11.5, p.text_tertiary)),
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        self.link_field(EditTarget::LinkAddress, &page.link, "Paste a link", cx, p)
                            .flex_1()
                            .min_w_0(),
                    )
                    .child(
                        self.link_field(EditTarget::LinkStart, &page.from, "Start, 0:00", cx, p)
                            .w(px(104.0))
                            .flex_none(),
                    ),
            )
            .child(text(
                "yap takes the sound and the picture, and keeps up to 10 minutes from the start \
                 you give. Take only what you may use.",
                12.0,
                p.text_secondary,
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(foot)
                    .child(
                        accent_button("get-link", p)
                            .when(!ready, |el| el.opacity(0.5))
                            .child("Get the sound")
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.edit = None;
                                this.fetch_link(cx);
                                cx.notify();
                            })),
                    ),
            )
    }

    pub fn render_link_page(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> Option<AnyElement> {
        let page = self.link_page.as_ref()?;
        // Its progress is drawn as it comes.
        let animating = page.is_busy();
        let body = match &page.fetching {
            Some(fetching) => self.render_fetching(fetching, cx, p),
            None if page.tool.is_none() => self.render_get_tool(page.installing, cx, p),
            None => self.render_link_form(page, cx, p),
        };
        let problem = page.problem.clone();
        let width = (dp(window.viewport_size().width) - 24.0).min(540.0);
        self.animating |= animating;
        Some(
            div()
                .id("link-behind")
                .absolute()
                .inset_0()
                .occlude()
                .bg(p.scrim_bg)
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        // A click beside it does not end a download.
                        if this.link_page.as_ref().is_some_and(|page| !page.is_busy()) {
                            this.close_link_page();
                        }
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .w(px(width))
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
                                .child(icon("icons/link.svg", px(16.0), p.accent))
                                .child(title("Sound from a link", 15.0, p).flex_1())
                                .child(
                                    icon_button(
                                        "close-link",
                                        "icons/close.svg",
                                        p.text_secondary,
                                        p,
                                    )
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.close_link_page();
                                            cx.notify();
                                        },
                                    )),
                                ),
                        )
                        .child(body)
                        .children(problem.map(|problem| text(problem, 12.5, p.amber))),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_start_follows_the_link_until_it_is_typed() {
        let mut page = LinkPage::default();
        page.typed("https://youtu.be/a?t=83");
        assert_eq!(page.from, "1:23");
        page.typed("https://youtu.be/b?t=3700");
        assert_eq!(page.from, "1:01:40");
        page.from = "5".into();
        page.typed("https://youtu.be/c?t=9");
        assert_eq!(page.from, "5");
    }
}
