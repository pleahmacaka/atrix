use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Colorize, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, EventEmitter, Hsla, SharedString, WeakEntity, Window, div, px, rems, rgb};

use crate::settings::Settings;
use crate::style::Palette;
use crate::workspace::{ACCENTS, Workspace};
use crate::{agents, motion};

pub struct OnboardingEvent;

pub struct Onboarding {
    workspace: WeakEntity<Workspace>,
    step: usize,
}

impl EventEmitter<OnboardingEvent> for Onboarding {}

impl Onboarding {
    pub fn new(workspace: WeakEntity<Workspace>) -> Self {
        Self { workspace, step: 0 }
    }

    fn change(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Settings),
    ) {
        let _ = self
            .workspace
            .update(cx, |workspace, cx| workspace.change(window, cx, edit));
        cx.notify();
    }

    fn render_look(&self, palette: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = Settings::get(cx);
        let acrylic = settings.acrylic;
        let accent = settings.accent.clone();

        let window = h_flex()
            .gap_2()
            .children(
                [("Frosted", true), ("Opaque", false)].map(|(name, frosted)| {
                    choice(
                        ("window", usize::from(frosted)),
                        name,
                        acrylic == frosted,
                        palette,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.change(window, cx, |settings| settings.acrylic = frosted);
                    }))
                }),
            );
        let swatches = h_flex()
            .gap_2()
            .flex_wrap()
            .children(ACCENTS.iter().enumerate().map(|(n, hex)| {
                let fill = Hsla::from(rgb(*hex));
                let color = Some(fill);
                let picked = match &accent {
                    Some(accent) => *accent == fill.to_hex(),
                    None => n + 1 == ACCENTS.len(),
                };
                div()
                    .id(("swatch", n))
                    .size_7()
                    .rounded_full()
                    .p(px(3.))
                    .border_2()
                    .border_color(if picked {
                        fill
                    } else {
                        gpui_kit::transparent_black()
                    })
                    .cursor_pointer()
                    .child(div().size_full().rounded_full().bg(fill))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let _ = this.workspace.update(cx, |workspace, cx| {
                            workspace.set_accent(color, window, cx);
                        });
                        cx.notify();
                    }))
            }));

        v_flex()
            .gap_5()
            .when(!crate::workspace::MOBILE, |column| {
                column.child(field(palette, "Window", window))
            })
            .child(field(palette, "Accent", swatches))
    }

    fn render_agents(&self, palette: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let list = self
            .workspace
            .upgrade()
            .map(|workspace| workspace.read(cx).agents())
            .unwrap_or_default();

        v_flex()
            .id("onboarding-agents")
            .gap_2()
            .max_h(rems(22.))
            .overflow_y_scroll()
            .when(list.is_empty(), |column| {
                column.child(
                    div()
                        .py_6()
                        .text_center()
                        .text_sm()
                        .text_color(palette.muted)
                        .child("No agents found. Install an agent CLI and sign in."),
                )
            })
            .children(list.iter().map(|agent| agents::card(agent, palette, cx)))
    }
}

fn choice(
    id: (&'static str, usize),
    name: &'static str,
    picked: bool,
    palette: &Palette,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    div()
        .id(id)
        .flex_1()
        .h_9()
        .flex()
        .items_center()
        .justify_center()
        .rounded_lg()
        .border_1()
        .text_sm()
        .cursor_pointer()
        .border_color(if picked {
            palette.text.opacity(0.6)
        } else {
            palette.border
        })
        .bg(if picked {
            palette.selected
        } else {
            palette.raised
        })
        .hover(|choice| choice.bg(palette.hover))
        .child(name)
}

fn field(palette: &Palette, title: &'static str, body: impl IntoElement) -> impl IntoElement {
    v_flex()
        .gap_2()
        .child(div().text_sm().text_color(palette.muted).child(title))
        .child(body)
}

const STEPS: [(&str, &str); 2] = [
    (
        "Make it yours",
        "Pick a look. You can change it later in Settings.",
    ),
    (
        "Your agents",
        "Agents found on this device and their usage.",
    ),
];

impl Render for Onboarding {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let (title, hint) = STEPS[self.step];
        let last = self.step + 1 == STEPS.len();
        let body = if self.step == 0 {
            self.render_look(&palette, cx).into_any_element()
        } else {
            self.render_agents(&palette, cx).into_any_element()
        };

        v_flex()
            .p_6()
            .gap_6()
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_xl().font_semibold().child(title))
                    .child(div().text_sm().text_color(palette.muted).child(hint)),
            )
            .child(motion::rise(
                div().child(body),
                SharedString::from(format!("onboarding/{}", self.step)),
            ))
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(h_flex().gap_1p5().children((0..STEPS.len()).map(|n| {
                        div()
                            .h_1p5()
                            .w(if n == self.step {
                                rems(1.25)
                            } else {
                                rems(0.375)
                            })
                            .rounded_full()
                            .bg(if n == self.step {
                                palette.text
                            } else {
                                palette.border
                            })
                    })))
                    .child(
                        h_flex()
                            .gap_2()
                            .when(self.step > 0, |row| {
                                row.child(
                                    Button::new("onboarding-back")
                                        .ghost()
                                        .label("Back")
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.step -= 1;
                                            cx.notify();
                                        })),
                                )
                            })
                            .child(
                                Button::new("onboarding-next")
                                    .primary()
                                    .label(if last { "Start" } else { "Next" })
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if last {
                                            cx.emit(OnboardingEvent);
                                        } else {
                                            this.step += 1;
                                            cx.notify();
                                        }
                                    })),
                            ),
                    ),
            )
    }
}
