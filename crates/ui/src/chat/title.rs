use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Icon, Sizable, StyledExt, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt, Context, Div, Entity, Focusable, SharedString, Subscription, Window, div, rems,
};

use super::{Chat, ChatEvent};
use crate::style::{Palette, badge};
use crate::touch::Touch;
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

    pub(super) fn render_title(
        &self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let folder = self.entry.folder();
        let failed = motion::presence("title-failed", self.title_failed.clone(), window, cx);
        let danger = palette.danger;

        h_flex()
            .gap_2()
            .min_w_0()
            .text_sm()
            .when(self.back, |row| {
                row.child(
                    Button::new("back")
                        .ghost()
                        .small()
                        .touch()
                        .icon(Icon::new(IconName::ArrowLeft))
                        .cursor_pointer()
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(ChatEvent::Back))),
                )
            })
            .child(badge(&folder, &self.entry.harness))
            .when_some(self.entry.remote.as_ref(), |row, workspace| {
                let (live, muted) = (palette.live, palette.muted);
                row.child(
                    div()
                        .flex_none()
                        .child(Icon::new(IconName::Server).size_3p5())
                        .with_spring(
                            "chat-remote",
                            motion::spring(workspace.connected),
                            move |icon, phase| {
                                icon.text_color(motion::mix(muted, live, phase.0.clamp(0., 1.)))
                            },
                        ),
                )
            })
            .when(!self.back, |row| {
                row.child(
                    div()
                        .flex_none()
                        .text_color(palette.muted)
                        .child(SharedString::from(folder.clone())),
                )
                .child(div().flex_none().text_color(palette.muted).child("/"))
            })
            .child(self.render_name(palette, window, cx))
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
            rems(0.875),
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
            .when(editing.is_none(), |target| target.cursor_pointer())
            .child(name)
            .on_click(cx.listener(|this, _, window, cx| this.edit_title(window, cx)));

        motion::hovered("title-hover", target, window, cx, move |target, t| {
            target.bg(hover.opacity(t)).border_color(border.opacity(t))
        })
    }
}
