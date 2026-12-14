use std::time::{Duration, Instant};

use atrix_client::{Agent, Remote};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Colorize, Root, StyledExt, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt, AnyElement, App, Bounds, Context, Hsla, SharedString, Window, div, px, rems, rgb,
    size,
};

use crate::settings::Settings;
use crate::style::Palette;
use crate::workspace::ACCENTS;
use crate::{agents, motion, smooth, spawn};

const RETRY: Duration = Duration::from_secs(3);

pub type Then = Box<dyn FnOnce(&mut App) -> anyhow::Result<()>>;

pub fn open(
    cx: &mut App,
    remote: Option<Remote>,
    focus: bool,
    then: Option<Then>,
) -> anyhow::Result<()> {
    let placed = Bounds::centered(None, size(px(560.), px(600.)), cx);

    cx.open_window(
        crate::window_options(cx, Some(placed), focus),
        |window, cx| {
            let onboarding = cx.new(|cx| Onboarding::new(remote, then, cx));
            cx.new(|cx| Root::new(onboarding, window, cx))
        },
    )?;

    Ok(())
}

pub struct Onboarding {
    remote: Option<Remote>,
    agents: Vec<Agent>,
    step: usize,
    then: Option<Then>,
    opened: Instant,
    leaving: Option<Instant>,
}

impl Onboarding {
    fn new(remote: Option<Remote>, then: Option<Then>, cx: &mut Context<Self>) -> Self {
        cx.spawn(async move |this, cx| {
            loop {
                let waiting = this.update(cx, |this, cx| {
                    let waiting = this.agents.is_empty();
                    if waiting {
                        this.load_agents(cx);
                    }

                    waiting
                });
                if !matches!(waiting, Ok(true)) {
                    break;
                }
                cx.background_executor().timer(RETRY).await;
            }
        })
        .detach();

        Self {
            remote,
            agents: Vec::new(),
            step: 0,
            then,
            opened: Instant::now(),
            leaving: None,
        }
    }

    fn load_agents(&self, cx: &mut Context<Self>) {
        let Some(remote) = self.remote.clone() else {
            return;
        };

        let listed = spawn(cx, async move { remote.agents().await });
        cx.spawn(async move |this, cx| {
            let Ok(listed) = listed.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| match listed {
                Ok(agents) => {
                    this.agents = agents;
                    cx.notify();
                }
                Err(error) => log::info!("cannot list agents: {error:#}"),
            });
        })
        .detach();
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.leaving.is_some() {
            return;
        }

        Settings::change(window, cx, |settings| settings.onboarded = true);
        self.leaving = Some(Instant::now());
        cx.notify();

        let exit = if cx.reduce_motion() {
            Duration::ZERO
        } else {
            motion::EXIT
        };
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(exit).await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(then) = this.then.take()
                    && let Err(error) = then(cx)
                {
                    log::error!("cannot open the window: {error:#}");
                }
                window.remove_window();
            });
        })
        .detach();
    }

    fn render_look(
        &self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let settings = Settings::get(cx);
        let acrylic = settings.acrylic;
        let accent = settings.accent.clone();

        let glass = h_flex()
            .gap_2()
            .children(
                [("Frosted", true), ("Opaque", false)].map(|(name, frosted)| {
                    self.choice(name, frosted, acrylic == frosted, palette, window, cx)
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
                    .cursor_pointer()
                    .child(div().size_full().rounded_full().bg(fill))
                    .on_click(move |_, window, cx| {
                        Settings::change(window, cx, |settings| {
                            settings.accent = color.map(|color| color.to_hex());
                        });
                    })
                    .with_spring(
                        ("swatch-ring", n),
                        motion::spring(picked),
                        move |swatch, phase| {
                            swatch.border_color(fill.opacity(phase.0.clamp(0., 1.)))
                        },
                    )
            }));

        v_flex()
            .gap_5()
            .when(!crate::workspace::MOBILE, |column| {
                column.child(field(palette, "Window", glass))
            })
            .child(field(palette, "Accent", swatches))
    }

    fn choice(
        &self,
        name: &'static str,
        frosted: bool,
        picked: bool,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let n = usize::from(frosted);
        let (raised, hover) = (palette.raised, palette.hover);
        let (border, ring) = (palette.border, palette.text.opacity(0.6));

        let face = div()
            .id(("window", n))
            .relative()
            .flex_1()
            .h_9()
            .flex()
            .items_center()
            .justify_center()
            .rounded_lg()
            .border_1()
            .text_sm()
            .cursor_pointer()
            .child(motion::highlight(
                ("window-picked", n),
                picked,
                palette.selected,
            ))
            .child(name)
            .on_click(move |_, window, cx| {
                Settings::change(window, cx, |settings| settings.acrylic = frosted);
            });

        motion::hovered(("window-hover", n), face, window, cx, move |face, t| {
            face.bg(motion::mix(raised, hover, t))
        })
        .with_spring(
            ("window-ring", n),
            motion::spring(picked),
            move |face, phase| {
                face.map_element(|face| face.border_color(motion::mix(border, ring, phase.0)))
            },
        )
        .into_any_element()
    }

    fn render_agents(
        &self,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let list = &self.agents;
        let empty = motion::presence("onboarding-agents", Some(list.is_empty()), window, cx);

        let body = v_flex()
            .id("onboarding-agents")
            .max_h(rems(22.))
            .overflow_y_scroll()
            .child(motion::band(empty, |&empty| {
                if empty {
                    return div()
                        .py_6()
                        .text_center()
                        .text_sm()
                        .text_color(palette.muted)
                        .child("No agents found")
                        .into_any_element();
                }

                v_flex()
                    .gap_2()
                    .children(agents::cards(
                        "onboarding-agent-cards",
                        list,
                        palette,
                        &|_, _, _| None,
                        &|_, _, _| None,
                        window,
                        cx,
                    ))
                    .into_any_element()
            }));

        smooth::region("onboarding-scroll", body, window, cx).surface(Palette::new(None).panel)
    }
}

fn field(palette: &Palette, title: &'static str, body: impl IntoElement) -> impl IntoElement {
    v_flex()
        .gap_2()
        .child(div().text_sm().text_color(palette.muted).child(title))
        .child(body)
}

const STEPS: [&str; 2] = ["Make it yours", "Your agents"];

impl Render for Onboarding {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let step = self.step;
        let last = step + 1 == STEPS.len();
        let (border, text) = (palette.border, palette.text);

        let steps = motion::presence("onboarding-step", Some(step), window, cx);
        let content = motion::band(steps, |&step| {
            let title = STEPS[step];
            let body = if step == 0 {
                self.render_look(&palette, window, cx).into_any_element()
            } else {
                self.render_agents(&palette, window, cx).into_any_element()
            };

            v_flex()
                .gap_6()
                .child(div().text_xl().font_semibold().child(title))
                .child(body)
                .into_any_element()
        });
        let back = motion::presence("onboarding-back", (step > 0).then_some(()), window, cx);
        let next = if last { "Start" } else { "Next" };
        let label = motion::presence("onboarding-next-label", Some(next), window, cx);

        let reduce = cx.reduce_motion();
        let now = Instant::now();
        let level = match self.leaving {
            Some(since) => motion::level(since, true, now, reduce),
            None => motion::level(self.opened, false, now, reduce),
        };
        if level < 1. || self.leaving.is_some() {
            window.request_animation_frame();
        }

        let body = v_flex()
            .flex_1()
            .min_h_0()
            .p_6()
            .gap_6()
            .opacity(level)
            .child(div().flex_1().min_h_0().child(content));

        v_flex()
            .size_full()
            .bg(palette.window)
            .text_color(palette.text)
            .child(TitleBar::new())
            .child(
                body.child(
                    h_flex()
                        .justify_between()
                        .items_center()
                        .child(h_flex().gap_1p5().children((0..STEPS.len()).map(|n| {
                            div().h_1p5().rounded_full().with_spring(
                                ("onboarding-dot", n),
                                motion::spring(n == step),
                                move |dot, phase| {
                                    dot.w(rems(0.375 + 0.875 * phase.0.max(0.)))
                                        .bg(motion::mix(border, text, phase.0))
                                },
                            )
                        })))
                        .child(
                            h_flex()
                                .gap_2()
                                .when(!back.is_empty(), |row| {
                                    row.child(motion::slot(back, |_| {
                                        Button::new("onboarding-back")
                                            .ghost()
                                            .label("Back")
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.step = this.step.saturating_sub(1);
                                                cx.notify();
                                            }))
                                            .into_any_element()
                                    }))
                                })
                                .child(
                                    Button::new("onboarding-next")
                                        .primary()
                                        .accessibility_label(next)
                                        .child(motion::slot(label, |label| {
                                            SharedString::from(*label).into_any_element()
                                        }))
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            if last {
                                                this.start(window, cx);
                                            } else {
                                                this.step += 1;
                                                cx.notify();
                                            }
                                        })),
                                ),
                        ),
                ),
            )
    }
}
