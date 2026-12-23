use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Icon, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyElement, Context, Div, Entity, Focusable, Rems, SharedString, Subscription, Window,
    div, px, rems,
};

use super::{Chat, ChatEvent, Place};
use crate::menu::{self, Dropdown};
use crate::style::Palette;
use crate::workspace::MOBILE;
use crate::{chrome, motion, spawn};

const CLOSE: Rems = rems(2.25);

pub struct Naming {
    input: Entity<InputState>,
    _subscription: Subscription,
}

impl Naming {
    pub fn focused(&self, window: &Window, cx: &gpui_kit::App) -> bool {
        self.input.focus_handle(cx).is_focused(window)
    }
}

impl Chat {
    fn edit_title(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.naming.is_some() {
            return;
        }
        let title = self.entry.label();
        let input = menu::rename_field("Untitled session", title, window, cx);
        let subscription =
            cx.subscribe_in(&input, window, |this, input, event, _, cx| match event {
                InputEvent::PressEnter { .. } | InputEvent::Blur => {
                    let title = input.read(cx).value().trim().to_owned();
                    this.naming = None;
                    this.rename(title, cx);
                }
                InputEvent::Focus => this.recent(cx),
                InputEvent::Change => cx.notify(),
            });

        self.naming = Some(Naming {
            input,
            _subscription: subscription,
        });
        self.title_failed = None;
        cx.notify();
    }

    pub(super) fn cancel_title(&mut self, cx: &mut Context<Self>) {
        self.naming = None;
        cx.notify();
    }

    fn rename(&mut self, title: String, cx: &mut Context<Self>) {
        cx.notify();
        if title.is_empty() || title == self.entry.label() {
            return;
        }

        let previous = self.entry.title.replace(title.clone());
        self.retitling = true;
        self.title_failed = None;
        let remote = self.remote.clone();
        let entry = self.entry.clone();
        let renamed = spawn(cx, async move {
            remote.retitle(&entry, &title).await?;
            anyhow::Ok(remote.stamp(&entry).await.unwrap_or_default())
        });

        cx.spawn(async move |this, cx| {
            let stamp = match renamed.await {
                Ok(Ok(stamp)) => Some(stamp),
                Ok(Err(error)) => {
                    log::warn!("cannot rename session: {error:#}");
                    None
                }
                Err(_) => None,
            };
            let _ = this.update(cx, |this, cx| {
                this.retitling = false;
                if let Some(stamp) = stamp {
                    if !stamp.is_empty() {
                        this.stamp = Some(stamp);
                    }
                    cx.emit(ChatEvent::Renamed);
                } else {
                    this.entry.title = previous;
                    this.title_failed = Some(
                        "Cannot rename this session. Check the connection and try again.".into(),
                    );
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn render_header(
        &self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let corner = chrome::corner(cx);
        let cornered = match self.place {
            Place::Fixed => true,
            Place::Pane => corner.pane == Some(cx.entity_id()),
            Place::Window => false,
        };
        let inset = if cornered { corner.inset } else { px(0.) };
        let close = match self.shared {
            true => CLOSE.to_pixels(window.rem_size()),
            false => px(0.),
        };
        let row = h_flex()
            .flex_none()
            .h_9()
            .px_5()
            .gap_2()
            .items_center()
            .when(self.shared, |row| row.pr(close))
            .child(self.render_title(palette, window, cx))
            // on the button itself, occlude() would block the menu, which listens on the button's parent
            .child(div().occlude().child(self.render_more("chat-more", cx)));

        row.when(inset > px(0.), |row| row.pr(inset + close))
    }

    pub(super) fn render_chrome(
        &self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let back = div()
            .relative()
            .occlude()
            .p_1()
            .rounded_full()
            .bg(palette.raised)
            .border_1()
            .border_color(palette.border.opacity(0.5))
            .shadow_lg()
            .child(
                Button::new("chat-back")
                    .ghost()
                    .small()
                    .rounded_full()
                    .size(px(if MOBILE { 48. } else { 36. }))
                    .icon(Icon::new(IconName::ArrowLeft))
                    .cursor_pointer()
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ChatEvent::Back))),
            );
        let pill = h_flex()
            .occlude()
            .items_center()
            .gap_0p5()
            .p_1()
            .rounded_full()
            .bg(palette.raised)
            .border_1()
            .border_color(palette.border.opacity(0.5))
            .shadow_lg()
            .child(
                Button::new("chat-new")
                    .ghost()
                    .small()
                    .rounded_full()
                    .size(px(if MOBILE { 48. } else { 36. }))
                    .icon(Icon::new(IconName::Plus))
                    .cursor_pointer()
                    .on_click(cx.listener(|_, _, window, cx| {
                        window.dispatch_action(Box::new(crate::NewSession), cx);
                    })),
            )
            .child(self.render_more("chat-more-chrome", cx));
        let editing = motion::presence(
            "chat-rename",
            self.naming.is_some().then_some(()),
            window,
            cx,
        );
        let rename = motion::slot(editing, |_| {
            h_flex()
                .occlude()
                .min_w(rems(14.))
                .px_3()
                .py_1p5()
                .rounded_2xl()
                .border_1()
                .border_color(palette.border)
                .bg(palette.raised)
                .shadow_lg()
                .child(self.render_name(palette, window, cx))
                .into_any_element()
        });
        let failed = motion::presence("chat-chrome-failed", self.title_failed.clone(), window, cx);
        let failed = motion::slot(failed, |text| {
            div()
                .px_3()
                .py_1p5()
                .rounded_full()
                .bg(palette.raised)
                .shadow_lg()
                .text_sm()
                .text_color(palette.danger)
                .child(text.clone())
                .into_any_element()
        });

        div()
            .relative()
            .w_full()
            .p_3()
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(back)
                    .child(pill),
            )
            .child(
                div()
                    .absolute()
                    .top(px(72.))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(v_flex().items_center().gap_2().child(rename).child(failed)),
            )
            .into_any_element()
    }

    pub(super) fn render_title(
        &self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let failed = motion::presence("title-failed", self.title_failed.clone(), window, cx);
        let danger = palette.danger;

        h_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .items_center()
            .ml(rems(-0.4375))
            .child(self.render_name(palette, window, cx))
            .child(
                motion::slot(failed, |text| {
                    div()
                        .truncate()
                        .text_sm()
                        .text_color(danger)
                        .child(text.clone())
                        .into_any_element()
                })
                .min_w_0()
                .overflow_hidden(),
            )
    }

    fn render_more(&self, id: &'static str, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let folder = self.entry.folder();
        let harness = self.entry.harness.clone();
        let linked = self
            .entry
            .remote
            .as_ref()
            .map(|workspace| workspace.connected);
        let pop = self.place == Place::Pane && !MOBILE;

        Button::new(id)
            .ghost()
            .small()
            .rounded_full()
            .size(px(if MOBILE { 48. } else { 36. }))
            .icon(Icon::new(IconName::Ellipsis))
            .cursor_pointer()
            .dropdown(Anchor::TopRight, move |mut menu, _, _| {
                menu = menu.label(SharedString::from(format!("{folder} / {harness}")));
                if let Some(connected) = linked {
                    menu = menu.label(if connected { "Connected" } else { "Offline" });
                }
                menu = menu.separator();
                let rename = view.clone();
                menu = menu.item(menu::item("Rename").icon(IconName::SquarePen).on_click(
                    move |_, window, cx| {
                        let _ = rename.update(cx, |this, cx| this.edit_title(window, cx));
                    },
                ));
                let find = view.clone();
                menu = menu.item(menu::item("Find").icon(IconName::Search).on_click(
                    move |_, window, cx| {
                        let _ = find.update(cx, |this, cx| this.open_find(window, cx));
                    },
                ));
                if pop {
                    let out = view.clone();
                    menu = menu.item(
                        menu::item("Pop out")
                            .icon(IconName::PictureInPicture2)
                            .on_click(move |_, _, cx| {
                                let _ = out.update(cx, |_, cx| cx.emit(ChatEvent::PopOut));
                            }),
                    );
                }
                menu
            })
    }

    fn render_name(
        &self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let editing = self.naming.as_ref().map(|naming| naming.input.clone());
        let (hover, border) = (palette.hover, palette.border);
        let view = cx.entity().downgrade();
        let name = menu::inline_name(
            "title-name",
            SharedString::from(self.entry.label()),
            editing.as_ref(),
            rems(0.9375),
            move |_, cx| {
                let _ = view.update(cx, |this, cx| this.cancel_title(cx));
            },
            cx,
        );
        let target = div()
            .id("title-label")
            .flex()
            .min_w_0()
            .max_w_full()
            .px_1p5()
            .py_0p5()
            .rounded_md()
            .border_1()
            .border_color(border.opacity(0.))
            .font_medium()
            .occlude()
            .when(editing.is_none(), |target| target.cursor_pointer())
            .child(name)
            .on_click(cx.listener(|this, _, window, cx| this.edit_title(window, cx)));

        motion::hovered("title-hover", target, window, cx, move |target, t| {
            target.bg(hover.opacity(t)).border_color(border.opacity(t))
        })
    }
}
