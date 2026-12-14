use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Icon, Sizable, StyledExt, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Div, Entity, Focusable, SharedString, Subscription, Window, div, rems};

use super::{Chat, ChatEvent};
use crate::style::{Palette, badge};
use crate::{menu, motion, spawn};

pub struct Naming {
    input: Entity<InputState>,
    _subscription: Subscription,
}

impl Naming {
    pub fn focused(&self, window: &Window, cx: &gpui_kit::App) -> bool {
        self.input.focus_handle(cx).is_focused(window)
    }
}

#[derive(Clone)]
enum Shown {
    Label(String),
    Edit(Entity<InputState>),
}

impl Chat {
    fn edit_title(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.entry.title.clone().unwrap_or_default();
        let input = cx.new(|cx| menu::field("Untitled session", window, cx));
        input.update(cx, |input, cx| {
            input.set_value(title, window, cx);
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        let subscription =
            cx.subscribe_in(&input, window, |this, input, event, _, cx| match event {
                InputEvent::PressEnter { .. } | InputEvent::Blur => {
                    let title = input.read(cx).value().trim().to_owned();
                    this.naming = None;
                    this.rename(title, cx);
                }
                InputEvent::Focus => this.recent(cx),
                InputEvent::Change => {}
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
        if title.is_empty() || self.entry.title.as_deref() == Some(title.as_str()) {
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

    pub(super) fn render_title(
        &self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let folder = self.entry.folder();
        let shown = match &self.naming {
            Some(naming) => (None, Shown::Edit(naming.input.clone())),
            None => {
                let label = self.entry.label();
                (Some(label.clone()), Shown::Label(label))
            }
        };
        let shown = motion::presence_by("chat-title", Some(shown), window, cx);
        let failed = motion::presence("title-failed", self.title_failed.clone(), window, cx);
        let (hover, border, danger) = (palette.hover, palette.border, palette.danger);

        h_flex()
            .gap_2()
            .min_w_0()
            .text_sm()
            .when(self.back, |row| {
                row.child(
                    Button::new("back")
                        .ghost()
                        .small()
                        .icon(Icon::new(IconName::ArrowLeft))
                        .cursor_pointer()
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(ChatEvent::Back))),
                )
            })
            .child(badge(&folder, &self.entry.harness))
            .when(!self.back, |row| {
                row.child(
                    div()
                        .flex_none()
                        .text_color(palette.muted)
                        .child(SharedString::from(folder.clone())),
                )
                .child(div().flex_none().text_color(palette.muted).child("/"))
            })
            .child(
                motion::slot(shown, |shown| match shown {
                    Shown::Label(label) => {
                        let target = div()
                            .id("title-label")
                            .max_w_full()
                            .px_1p5()
                            .py_0p5()
                            .rounded_md()
                            .border_1()
                            .border_color(border.opacity(0.))
                            .truncate()
                            .font_medium()
                            .cursor_pointer()
                            .child(SharedString::from(label.clone()))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.edit_title(window, cx)),
                            );

                        motion::hovered("title-hover", target, window, cx, move |target, t| {
                            target.bg(hover.opacity(t)).border_color(border.opacity(t))
                        })
                        .into_any_element()
                    }
                    Shown::Edit(input) => div()
                        .w(rems(18.))
                        .child(menu::input(input, window, cx, |input| input.xsmall()))
                        .into_any_element(),
                })
                .min_w_0()
                .overflow_hidden(),
            )
            .child(
                motion::slot(failed, |text| {
                    div()
                        .truncate()
                        .text_color(danger)
                        .child(text.clone())
                        .into_any_element()
                })
                .min_w_0()
                .overflow_hidden(),
            )
    }
}
