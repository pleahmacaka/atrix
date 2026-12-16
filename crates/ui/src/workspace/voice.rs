use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use bytesize::ByteSize;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnimationExt, AnyElement, Context, SharedString, Task, Window, div, px, relative, rems, rgba,
    svg,
};

use super::Workspace;
use super::preferences::{Filter, group, row};
use crate::inbox::{Inbox, Item, Kind, Progress, State as Status};
use crate::motion;
use crate::settings::Settings;
use crate::style::Palette;
use crate::voice::{self, Fetch, MODELS, Model};

const PROGRESS: Duration = Duration::from_millis(250);

const OLD: &str = "Old model files";

#[derive(Clone, Copy, PartialEq)]
enum State {
    Idle,
    Fetching(u32),
    Failed,
    Installed,
}

impl State {
    fn key(self) -> Self {
        match self {
            Self::Fetching(_) => Self::Fetching(0),
            state => state,
        }
    }
}

pub(super) struct Voice {
    fetches: HashMap<&'static str, Arc<Fetch>>,
    failed: HashSet<&'static str>,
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
            failed: HashSet::new(),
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
}

impl Workspace {
    fn voice_state(&self, model: &Model) -> State {
        match self.voice.fetches.get(model.repo) {
            Some(fetch) => State::Fetching((fetch.progress() * 100.).floor() as u32),
            None if self.voice.failed.contains(model.repo) => State::Failed,
            None if self.voice.installed.contains(model.repo) => State::Installed,
            None => State::Idle,
        }
    }

    fn fetch(&mut self, data: PathBuf, model: &'static Model, cx: &mut Context<Self>) {
        self.voice.failed.remove(model.repo);
        self.voice
            .fetches
            .insert(model.repo, voice::start(&data, model));
        self.track_models(&data, cx);
        self.voice.ticker = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(PROGRESS).await;
                let busy = this.update(cx, |this, cx| {
                    this.track_models(&data, cx);
                    cx.notify();

                    !this.voice.fetches.is_empty()
                });
                if !matches!(busy, Ok(true)) {
                    break;
                }
            }
        });
        cx.notify();
    }

    fn track_models(&mut self, data: &Path, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();

        for model in &MODELS {
            let Some(fetch) = self.voice.fetches.get(model.repo).cloned() else {
                continue;
            };
            let id = format!("model/{}", model.repo);
            if !fetch.finished() {
                let (done, total) = fetch.bytes();
                let view = view.clone();
                let item = Item::new(
                    id,
                    Kind::Model,
                    format!("Downloading {}", model.name),
                    Status::Running,
                )
                .action("cancel", IconName::X, "Cancel", move |_, cx| {
                    let _ = view.update(cx, |this, cx| this.cancel(model, cx));
                });
                let item = if total == 0 {
                    item.progress(Progress::Indeterminate)
                } else {
                    item.progress(Progress::Fraction(done as f32 / total as f32))
                        .detail(format!("{} / {}", amount(done), amount(total)))
                };
                Inbox::put(item, cx);
                continue;
            }

            self.voice.fetches.remove(model.repo);
            self.voice.recheck(data, model);
            if fetch.failed().is_some() {
                self.voice.failed.insert(model.repo);
                let view = view.clone();
                let data = data.to_owned();
                let item = Item::new(id, Kind::Model, model.name, Status::Failed)
                    .detail("Cannot download the model, check the connection and retry.")
                    .action("retry", IconName::RotateCw, "Retry", move |_, cx| {
                        let _ = view.update(cx, |this, cx| this.fetch(data.clone(), model, cx));
                    })
                    .dismissible();
                Inbox::put(item, cx);
            } else {
                let item = Item::new(
                    id,
                    Kind::Model,
                    format!("{} installed", model.name),
                    Status::Done,
                )
                .dismissible();
                Inbox::put(item, cx);
            }
        }
    }

    fn cancel(&mut self, model: &'static Model, cx: &mut Context<Self>) {
        if let Some(fetch) = self.voice.fetches.remove(model.repo) {
            fetch.cancel();
        }
        Inbox::remove(&format!("model/{}", model.repo), cx);
        cx.notify();
    }

    fn uninstall(&mut self, data: PathBuf, model: &'static Model, cx: &mut Context<Self>) {
        self.voice.fetches.remove(model.repo);
        self.voice.failed.remove(model.repo);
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

    fn discard(&mut self, data: PathBuf, cx: &mut Context<Self>) {
        let names: Vec<String> = self
            .voice
            .leftovers
            .iter()
            .map(|(name, _)| name.clone())
            .collect();
        let removed = cx.background_executor().spawn(async move {
            for name in names {
                if let Err(error) = voice::discard(&data, &name) {
                    log::warn!("cannot remove {name}: {error:#}");
                }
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
        let size: u64 = self.voice.leftovers.iter().map(|(_, size)| size).sum();
        let shown = (!self.voice.leftovers.is_empty() && filter.admits(OLD)).then_some(size);

        motion::presence("voice-leftovers", shown, window, cx)
            .iter()
            .map(|phase| {
                let data = data.to_owned();
                let line = titled(OLD, false, palette).child(
                    h_flex()
                        .flex_none()
                        .gap_3()
                        .items_center()
                        .child(
                            div()
                                .text_sm()
                                .text_color(palette.muted)
                                .child(ByteSize::b(phase.value).display().si().to_string()),
                        )
                        .child(
                            Button::new("remove-leftovers")
                                .ghost()
                                .small()
                                .label("Remove")
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.discard(data.clone(), cx);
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

        let installed = !self.voice.installed.is_empty() || voice::route::remote_ready(cx);
        let fetching = !self.voice.fetches.is_empty();
        let fetch = data.clone();
        let enable = row("Voice input").child(
            Switch::new("voice-input")
                .checked((installed || fetching) && Settings::get(cx).voice)
                .cursor_pointer()
                .on_click(cx.listener(move |this, checked: &bool, window, cx| {
                    if *checked && !installed && this.voice.fetches.is_empty() {
                        this.fetch(fetch.clone(), &MODELS[0], cx);
                    }
                    this.change(window, cx, |settings| settings.voice = *checked);
                })),
        );

        let models = v_flex().children(MODELS.iter().map(|model| {
            let state = self.voice_state(model);
            let shown = motion::presence_by(
                SharedString::from(format!("voice/{}", model.repo)),
                Some((state.key(), state)),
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
            || self.voice.leftovers.iter().any(|_| filter.admits(OLD));

        v_flex()
            .child(group(
                "voice-input",
                filter.admits("Voice input"),
                palette,
                enable,
                window,
                cx,
            ))
            .child(self.render_recognition(filter, palette, window, cx))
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
                                .with_spring(
                                    id("progress"),
                                    motion::spring(*percent as f32 / 100.),
                                    |bar, width| bar.w(relative(width.clamp(0., 1.))),
                                ),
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
    [
        "Voice input",
        super::recognition::DEVICE,
        super::recognition::SHARE,
    ]
    .into_iter()
    .chain(MODELS.iter().map(|model| model.name))
    .chain([OLD])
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

fn amount(bytes: u64) -> String {
    ByteSize::b(bytes).display().si().to_string()
}
