use std::collections::{HashMap, HashSet};
use std::mem::discriminant;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use bytesize::ByteSize;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, SharedString, Task, Window, div, px, relative, rems, rgba, svg,
};

use super::Workspace;
use super::preferences::{Filter, group, row};
use crate::motion;
use crate::settings::Settings;
use crate::style::Palette;
use crate::voice::{self, Fetch, MODELS, Model};

const PROGRESS: Duration = Duration::from_millis(250);

#[derive(Clone, PartialEq)]
enum State {
    Idle,
    Fetching(u32),
    Failed,
    Installed,
}

pub(super) struct Voice {
    fetches: HashMap<&'static str, Arc<Fetch>>,
    installed: HashSet<&'static str>,
    leftovers: Vec<(String, u64)>,
    ticker: Task<()>,
}

impl Voice {
    pub(super) fn new(data: Option<&Path>) -> Self {
        let installed = data.map_or_else(HashSet::new, |data| {
            MODELS
                .iter()
                .filter(|model| voice::installed(data, model))
                .map(|model| model.repo)
                .collect()
        });

        Self {
            fetches: HashMap::new(),
            installed,
            leftovers: data.map(voice::leftovers).unwrap_or_default(),
            ticker: Task::ready(()),
        }
    }

    fn recheck(&mut self, data: &Path, model: &Model) {
        if voice::installed(data, model) {
            self.installed.insert(model.repo);
        } else {
            self.installed.remove(model.repo);
        }
    }

    fn busy(&self) -> bool {
        self.fetches.values().any(|fetch| !fetch.finished())
    }
}

impl Workspace {
    fn voice_state(&self, model: &Model) -> State {
        match self.voice.fetches.get(model.repo) {
            Some(fetch) if !fetch.finished() => {
                State::Fetching((fetch.progress() * 100.).floor() as u32)
            }
            Some(fetch) if fetch.failed().is_some() => State::Failed,
            _ if self.voice.installed.contains(model.repo) => State::Installed,
            _ => State::Idle,
        }
    }

    fn fetch(&mut self, data: PathBuf, model: &'static Model, cx: &mut Context<Self>) {
        self.voice
            .fetches
            .insert(model.repo, voice::start(&data, model));
        self.voice.ticker = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(PROGRESS).await;
                let busy = this.update(cx, |this, cx| {
                    let done: Vec<&'static Model> = MODELS
                        .iter()
                        .filter(|model| {
                            this.voice
                                .fetches
                                .get(model.repo)
                                .is_some_and(|fetch| fetch.finished())
                        })
                        .collect();
                    for model in done {
                        this.voice.recheck(&data, model);
                    }
                    cx.notify();

                    this.voice.busy()
                });
                if !matches!(busy, Ok(true)) {
                    break;
                }
            }
        });
        cx.notify();
    }

    fn cancel(&mut self, model: &'static Model, cx: &mut Context<Self>) {
        if let Some(fetch) = self.voice.fetches.remove(model.repo) {
            fetch.cancel();
        }
        cx.notify();
    }

    fn uninstall(&mut self, data: PathBuf, model: &'static Model, cx: &mut Context<Self>) {
        self.voice.fetches.remove(model.repo);
        let folder = data.clone();
        let removed = cx
            .background_executor()
            .spawn(async move { voice::remove(&folder, model) });
        cx.spawn(async move |this, cx| {
            if let Err(error) = removed.await {
                log::warn!("cannot remove {}: {error:#}", model.repo);
            }
            let _ = this.update(cx, |this, cx| {
                this.voice.recheck(&data, model);
                cx.notify();
            });
        })
        .detach();
    }

    fn discard(&mut self, data: PathBuf, name: String, cx: &mut Context<Self>) {
        let removed = cx.background_executor().spawn(async move {
            if let Err(error) = voice::discard(&data, &name) {
                log::warn!("cannot remove {name}: {error:#}");
            }
            voice::leftovers(&data)
        });
        cx.spawn(async move |this, cx| {
            let leftovers = removed.await;
            let _ = this.update(cx, |this, cx| {
                this.voice.leftovers = leftovers;
                cx.notify();
            });
        })
        .detach();
    }

    fn render_leftovers(
        &self,
        filter: &Filter,
        data: &Path,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let shown = self
            .voice
            .leftovers
            .iter()
            .filter(|(name, _)| filter.admits(name))
            .map(|leftover| (leftover.0.clone(), leftover.clone()))
            .collect();

        motion::presence_list("voice-leftovers", shown, window, cx)
            .iter()
            .map(|phase| {
                let (name, size) = phase.value.clone();
                let data = data.to_owned();
                let line = titled(name.clone(), name.contains("cohere"), palette).child(
                    h_flex()
                        .flex_none()
                        .gap_3()
                        .items_center()
                        .child(
                            div()
                                .text_sm()
                                .text_color(palette.muted)
                                .child(ByteSize::b(size).display().si().to_string()),
                        )
                        .child(
                            Button::new(SharedString::from(format!("remove-leftover/{name}")))
                                .ghost()
                                .small()
                                .label("Remove")
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.discard(data.clone(), name.clone(), cx);
                                })),
                        ),
                );

                motion::row(phase, line)
            })
            .collect()
    }

    pub(super) fn render_voice(
        &self,
        filter: &Filter,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(data) = cx.global::<crate::Profile>().data_dir.clone() else {
            return div().into_any_element();
        };

        let installed = !self.voice.installed.is_empty();
        let enable = row("Voice input").child(
            Switch::new("voice-input")
                .checked(installed && Settings::get(cx).voice)
                .disabled(!installed)
                .when(installed, |switch| switch.cursor_pointer())
                .on_click(cx.listener(|this, checked: &bool, window, cx| {
                    this.change(window, cx, |settings| settings.voice = *checked);
                })),
        );

        let models = v_flex().children(MODELS.iter().map(|model| {
            let state = self.voice_state(model);
            let shown = motion::presence_by(
                SharedString::from(format!("voice/{}", model.repo)),
                Some((discriminant(&state), state)),
                window,
                cx,
            );
            let data = data.clone();
            let line = titled(model.name, true, palette).child(
                motion::slot(shown, |state| {
                    self.render_voice_action(state, model, data.clone(), palette, cx)
                })
                .flex_none(),
            );

            self.keep(filter, model.name, line, window, cx)
        }));
        let models = models.children(self.render_leftovers(filter, &data, palette, window, cx));
        let models_open = MODELS.iter().any(|model| filter.admits(model.name))
            || self
                .voice
                .leftovers
                .iter()
                .any(|(name, _)| filter.admits(name));

        v_flex()
            .child(group(
                "voice-input",
                filter.admits("Voice input"),
                palette,
                enable,
                window,
                cx,
            ))
            .child(group(
                "voice-models",
                models_open,
                palette,
                models,
                window,
                cx,
            ))
            .into_any_element()
    }

    fn render_voice_action(
        &self,
        state: &State,
        model: &'static Model,
        data: PathBuf,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = |name: &str| SharedString::from(format!("{name}/{}", model.repo));
        let muted = |text: SharedString| div().text_sm().text_color(palette.muted).child(text);

        match state {
            State::Idle => h_flex()
                .gap_3()
                .items_center()
                .child(muted(model.size.into()))
                .child(
                    Button::new(id("download"))
                        .small()
                        .label("Download")
                        .cursor_pointer()
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.fetch(data.clone(), model, cx)),
                        ),
                )
                .into_any_element(),
            State::Fetching(percent) => h_flex()
                .gap_3()
                .items_center()
                .child(
                    div()
                        .w(rems(6.))
                        .h(px(4.))
                        .rounded_full()
                        .bg(palette.border)
                        .child(
                            div()
                                .h_full()
                                .rounded_full()
                                .bg(cx.theme().primary)
                                .w(relative(*percent as f32 / 100.)),
                        ),
                )
                .child(
                    muted(format!("{percent}%").into())
                        .w(rems(2.5))
                        .text_right(),
                )
                .child(
                    Button::new(id("cancel"))
                        .ghost()
                        .small()
                        .label("Cancel")
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| this.cancel(model, cx))),
                )
                .into_any_element(),
            State::Failed => h_flex()
                .gap_3()
                .items_center()
                .child(
                    div()
                        .text_sm()
                        .text_color(palette.danger)
                        .child("Download failed"),
                )
                .child(
                    Button::new(id("retry"))
                        .small()
                        .label("Retry")
                        .cursor_pointer()
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.fetch(data.clone(), model, cx)),
                        ),
                )
                .into_any_element(),
            State::Installed => h_flex()
                .gap_3()
                .items_center()
                .child(muted(model.size.into()))
                .child(
                    Button::new(id("remove"))
                        .ghost()
                        .small()
                        .label("Remove")
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if this.voice.installed.len() == 1 {
                                this.change(window, cx, |settings| settings.voice = false);
                            }
                            this.uninstall(data.clone(), model, cx)
                        })),
                )
                .into_any_element(),
        }
    }
}

pub(super) fn names() -> Vec<String> {
    std::iter::once("Voice input")
        .chain(MODELS.iter().map(|model| model.name))
        .map(str::to_owned)
        .collect()
}

fn titled(
    name: impl Into<SharedString>,
    logo: bool,
    palette: &Palette,
) -> motion::Edge<gpui_kit::Div> {
    let name = name.into();
    let logo = crate::assets::logo("cohere").filter(|_| logo);

    motion::edge(h_flex())
        .border_t_1()
        .border_color(rgba(0xffffff0d))
        .justify_between()
        .items_center()
        .gap_6()
        .py_3()
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_2()
                .items_center()
                .when_some(logo, |title, logo| {
                    title.child(
                        svg()
                            .path(logo)
                            .size_4()
                            .flex_none()
                            .text_color(palette.text),
                    )
                })
                .child(div().min_w_0().truncate().child(name)),
        )
}
