use std::collections::HashSet;

use atrix_client::{Agent, Profile, Profiles, Remote};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::InputState;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::shimmer::ShimmerText;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyElement, App, Context, Entity, Global, SharedString, WeakEntity, Window, div,
};

use super::preferences::{failure, reveal};
use super::{Workspace, outdated};
use crate::inbox::{Inbox, Item, Kind, Progress, State};
use crate::menu::{self, Dropdown};
use crate::style::Palette;
use crate::{agents, motion, spawn};

#[derive(Default)]
struct Book {
    lists: Vec<(Remote, Profiles)>,
    loading: bool,
    generation: u64,
    busy: HashSet<String>,
    form: Option<Form>,
}

impl Global for Book {}

#[derive(Clone)]
struct Form {
    name: Entity<InputState>,
    path: Entity<InputState>,
    harness: Option<String>,
    device: usize,
    custom: bool,
    error: Option<String>,
    sending: bool,
}

#[derive(Clone)]
struct Shown {
    device: usize,
    place: Option<String>,
    profile: Profile,
    busy: bool,
}

type View = WeakEntity<Workspace>;

fn book(cx: &App) -> Option<&Book> {
    cx.try_global::<Book>()
}

fn edit(cx: &mut App, change: impl FnOnce(&mut Book)) {
    cx.update_default_global::<Book, _>(|book, _| change(book));
}

fn change_form(cx: &mut App, change: impl FnOnce(&mut Form)) {
    edit(cx, |book| {
        if let Some(form) = book.form.as_mut() {
            change(form);
        }
    });
}

fn edit_form(view: &View, cx: &mut App, change: impl FnOnce(&mut Form)) {
    change_form(cx, change);
    let _ = view.update(cx, |_, cx| cx.notify());
}

fn key(device: usize, name: &str) -> String {
    format!("profile/{device}/{name}")
}

fn remote(device: usize, cx: &App) -> Option<Remote> {
    Some(book(cx)?.lists.get(device)?.0.clone())
}

fn answered<T, E>(result: Result<anyhow::Result<T>, E>) -> anyhow::Result<T> {
    result.unwrap_or_else(|_| Err(anyhow::anyhow!("The device stopped answering")))
}

impl Workspace {
    pub(super) fn ensure_profiles(&self, cx: &mut Context<Self>) {
        let stale =
            book(cx).is_none_or(|book| !book.loading && book.lists.len() != self.devices.len());
        if stale {
            self.load_profiles(cx);
        }
    }

    fn load_profiles(&self, cx: &mut Context<Self>) {
        if book(cx).is_some_and(|book| book.loading) {
            return;
        }
        let mut generation = 0;
        edit(cx, |book| {
            book.loading = true;
            book.generation += 1;
            generation = book.generation;
        });
        let remotes: Vec<Remote> = (self.devices.iter())
            .map(|device| device.remote.clone())
            .collect();
        let listed = spawn(
            cx,
            futures::future::join_all(remotes.clone().into_iter().map(|remote| async move {
                let profiles = remote.profiles().await.unwrap_or_default();

                (remote, profiles)
            })),
        );
        let refreshed = spawn(
            cx,
            futures::future::join_all(
                remotes
                    .into_iter()
                    .map(|remote| async move { remote.refresh_profiles().await.ok() }),
            ),
        );

        cx.spawn(async move |this, cx| {
            let lists = listed.await.unwrap_or_default();
            let _ = this.update(cx, |_, cx| {
                edit(cx, |book| {
                    book.lists = lists;
                    book.loading = false;
                });
                cx.notify();
            });

            let fresh = refreshed.await.unwrap_or_default();
            let _ = this.update(cx, |_, cx| {
                edit(cx, |book| {
                    if book.generation != generation {
                        return;
                    }
                    for (slot, fresh) in book.lists.iter_mut().zip(fresh) {
                        if let Some(fresh) = fresh {
                            slot.1 = fresh;
                        }
                    }
                });
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn profile_harnesses(&self, cx: &App) -> Vec<Agent> {
        let mut extra: Vec<Agent> = Vec::new();
        let lists = book(cx).into_iter().flat_map(|book| &book.lists);

        for profile in lists.flat_map(|(_, listed)| &listed.profiles) {
            let known = self.agents.iter().chain(&extra);
            if known.clone().all(|agent| agent.harness != profile.harness) {
                extra.push(bare(&profile.harness));
            }
        }

        extra
    }

    fn install_profile(&mut self, device: usize, name: String, cx: &mut Context<Self>) {
        let Some((remote, harness)) = book(cx).and_then(|book| {
            let (remote, listed) = book.lists.get(device)?;
            let profile = listed
                .profiles
                .iter()
                .find(|profile| profile.name == name)?;

            Some((remote.clone(), profile.harness.clone()))
        }) else {
            return;
        };
        let id = key(device, &name);
        edit(cx, |book| {
            book.busy.insert(id.clone());
        });
        let running = Item::new(
            id.clone(),
            Kind::Agent(harness.clone()),
            format!("Installing {name}"),
            State::Running,
        );
        Inbox::put(running.progress(Progress::Indeterminate), cx);
        let done = spawn(cx, {
            let name = name.clone();
            async move { remote.install_profile(&name).await }
        });

        cx.spawn(async move |this, cx| {
            let result = answered(done.await);
            let _ = this.update(cx, |this, cx| {
                edit(cx, |book| {
                    book.busy.remove(&id);
                    let listed = book.lists.get_mut(device).map(|(_, listed)| listed);
                    let slot = listed.and_then(|listed| {
                        listed
                            .profiles
                            .iter_mut()
                            .find(|profile| profile.name == name)
                    });
                    if let (Some(slot), Ok(installed)) = (slot, &result) {
                        *slot = installed.clone();
                    }
                });
                let item = match result {
                    Ok(_) => Item::new(
                        id,
                        Kind::Agent(harness),
                        format!("Installed {name}"),
                        State::Done,
                    ),
                    Err(error) => Item::new(
                        id,
                        Kind::Agent(harness),
                        format!("Cannot install {name}"),
                        State::Failed,
                    )
                    .detail(format!("{error:#}. Retry from Settings.")),
                };
                Inbox::put(item.dismissible(), cx);
                this.load_profiles(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn remove_profile(&mut self, device: usize, name: String, cx: &mut Context<Self>) {
        let Some(remote) = remote(device, cx) else {
            return;
        };
        let id = key(device, &name);
        edit(cx, |book| {
            book.busy.insert(id.clone());
        });
        let done = spawn(cx, async move { remote.remove_profile(&name).await });

        cx.spawn(async move |this, cx| {
            let failed = answered(done.await).err();
            let _ = this.update(cx, |this, cx| {
                edit(cx, |book| {
                    book.busy.remove(&id);
                });
                if let Some(error) = failed {
                    let item = Item::new(id, Kind::App, "Cannot remove profile", State::Failed)
                        .detail(format!("{error:#}. Try again."));
                    Inbox::put(item.dismissible(), cx);
                }
                this.load_profiles(cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn create_profile(&mut self, cx: &mut Context<Self>) {
        let Some(form) = book(cx).and_then(|book| book.form.clone()) else {
            return;
        };
        let Some(harness) = form.harness.clone() else {
            change_form(cx, |form| form.error = Some("Pick a harness.".to_owned()));
            cx.notify();
            return;
        };
        let Some(remote) = remote(form.device, cx) else {
            return;
        };
        let name = form.name.read(cx).value().trim().to_owned();
        let path = form.path.read(cx).value().trim().to_owned();
        let path = (form.custom && !path.is_empty()).then_some(path);
        let device = form.device;
        change_form(cx, |form| {
            form.sending = true;
            form.error = None;
        });
        cx.notify();
        let created = spawn(cx, async move {
            remote
                .create_profile(&harness, &name, path.as_deref())
                .await
        });

        cx.spawn(async move |this, cx| {
            let result = answered(created.await);
            let _ = this.update(cx, |this, cx| match result {
                Ok(profile) => {
                    edit(cx, |book| {
                        book.form = None;
                        if let Some((_, listed)) = book.lists.get_mut(device) {
                            listed.profiles.push(profile.clone());
                        }
                    });
                    this.install_profile(device, profile.name, cx);
                }
                Err(error) => {
                    change_form(cx, |form| {
                        form.sending = false;
                        form.error = Some(format!("{error:#}."));
                    });
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

pub(super) fn rows(
    harness: &str,
    view: &View,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let book = book(cx)?;
    let shown: Vec<(String, Shown)> = book
        .lists
        .iter()
        .enumerate()
        .flat_map(|(device, (remote, listed))| {
            listed
                .profiles
                .iter()
                .filter(|profile| profile.harness == harness)
                .map(move |profile| (device, remote, profile))
        })
        .map(|(device, remote, profile)| {
            let id = key(device, &profile.name);
            let shown = Shown {
                device,
                place: (device > 0).then(|| remote.name.clone()),
                profile: profile.clone(),
                busy: book.busy.contains(&id),
            };

            (id, shown)
        })
        .collect();
    let any = !shown.is_empty();
    let palette = Palette::of(cx);
    let phases = motion::presence_list(
        SharedString::from(format!("profiles/{harness}")),
        shown,
        window,
        cx,
    );
    let rows: Vec<AnyElement> = phases
        .iter()
        .map(|phase| motion::row(phase, row(&phase.value, view, &palette, window, cx)))
        .collect();

    (any || !rows.is_empty()).then(|| v_flex().gap_1().children(rows).into_any_element())
}

pub(super) fn add(view: &View, window: &mut Window, cx: &mut App) -> AnyElement {
    let form = book(cx).and_then(|book| book.form.clone());
    let opener = view.clone();
    let toggle = Button::new("profile-add")
        .small()
        .ghost()
        .icon(IconName::Plus)
        .label("Add profile")
        .cursor_pointer()
        .on_click(move |_, window, cx| {
            let open = book(cx).is_some_and(|book| book.form.is_some());
            let form = (!open).then(|| Form {
                name: cx.new(|cx| menu::field("Name", window, cx)),
                path: cx.new(|cx| menu::field("Folder", window, cx)),
                harness: None,
                device: 0,
                custom: false,
                error: None,
                sending: false,
            });
            edit(cx, |book| book.form = form);
            let _ = opener.update(cx, |_, cx| cx.notify());
        });
    let shown = motion::presence_by("profile-form", form.map(|form| ((), form)), window, cx);

    v_flex()
        .gap_2()
        .child(h_flex().child(toggle))
        .child(motion::band(shown, |form| {
            form_body(form, view, window, cx)
        }))
        .into_any_element()
}

fn form_body(form: &Form, view: &View, window: &mut Window, cx: &mut App) -> AnyElement {
    let palette = Palette::of(cx);
    let lists: Vec<(String, Vec<String>)> = book(cx)
        .map(|book| {
            book.lists
                .iter()
                .map(|(remote, listed)| (remote.name.clone(), listed.isolated.clone()))
                .collect()
        })
        .unwrap_or_default();
    let isolated = lists
        .get(form.device)
        .map(|(_, isolated)| isolated.clone())
        .unwrap_or_default();
    let field = |state: &Entity<InputState>, window: &mut Window, cx: &mut App| {
        menu::editable(state)
            .flex_1()
            .child(menu::input(state, window, cx, |input| {
                input.rounded_lg().px_2()
            }))
    };

    let picker = {
        let (view, current) = (view.clone(), form.harness.clone());
        Button::new("profile-harness")
            .small()
            .outline()
            .label(
                current
                    .as_deref()
                    .map_or("Harness".to_owned(), agents::name),
            )
            .dropdown_caret(true)
            .cursor_pointer()
            .dropdown(Anchor::TopLeft, move |menu, _, _| {
                isolated.iter().fold(menu, |menu, harness| {
                    let (view, picked) = (view.clone(), harness.clone());
                    menu.item(
                        PopupMenuItem::new(agents::name(harness))
                            .checked(current.as_ref() == Some(harness))
                            .on_click(move |_, _, cx| {
                                let picked = picked.clone();
                                edit_form(&view, cx, |form| form.harness = Some(picked));
                            }),
                    )
                })
            })
    };
    let device = (lists.len() > 1).then(|| {
        let (view, current) = (view.clone(), form.device);
        let names: Vec<String> = lists.iter().map(|(name, _)| name.clone()).collect();
        Button::new("profile-device")
            .small()
            .outline()
            .label(names.get(current).cloned().unwrap_or_default())
            .dropdown_caret(true)
            .cursor_pointer()
            .dropdown(Anchor::TopLeft, move |menu, _, _| {
                names.iter().enumerate().fold(menu, |menu, (index, name)| {
                    let view = view.clone();
                    menu.item(
                        PopupMenuItem::new(name.clone())
                            .checked(index == current)
                            .on_click(move |_, _, cx| {
                                edit_form(&view, cx, |form| {
                                    form.device = index;
                                    form.harness = None;
                                });
                            }),
                    )
                })
            })
    });
    let custom = {
        let view = view.clone();
        Switch::new("profile-custom")
            .checked(form.custom)
            .cursor_pointer()
            .on_click(move |checked: &bool, _, cx| {
                let checked = *checked;
                edit_form(&view, cx, |form| form.custom = checked);
            })
    };
    let create = {
        let view = view.clone();
        Button::new("profile-create")
            .small()
            .primary()
            .label("Create")
            .disabled(form.sending)
            .cursor_pointer()
            .on_click(move |_, _, cx| {
                let _ = view.update(cx, |this, cx| this.create_profile(cx));
            })
    };

    v_flex()
        .gap_2()
        .p_3()
        .rounded_xl()
        .border_1()
        .border_color(palette.border)
        .bg(palette.raised)
        .child(
            h_flex()
                .gap_2()
                .child(field(&form.name, window, cx))
                .child(picker)
                .children(device),
        )
        .child(
            h_flex()
                .gap_2()
                .text_sm()
                .child(div().flex_1().child("Custom location"))
                .child(custom),
        )
        .child(reveal(
            "profile-path",
            form.custom,
            field(&form.path, window, cx),
            window,
            cx,
        ))
        .child(failure(
            "profile-error",
            form.error.clone().map(SharedString::from),
            &palette,
            window,
            cx,
        ))
        .child(h_flex().justify_end().child(create))
        .into_any_element()
}

fn bare(harness: &str) -> Agent {
    Agent {
        harness: harness.to_owned(),
        ..Agent::default()
    }
}

fn row(
    shown: &Shown,
    view: &View,
    palette: &Palette,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let profile = &shown.profile;
    let id = |part: &str| SharedString::from(format!("{part}/{}/{}", shown.device, profile.name));
    let agent = profile.agent.as_ref();
    let text = match agent {
        Some(agent) => {
            let version = agent
                .version
                .as_deref()
                .map(agents::tag)
                .unwrap_or_default();
            match &agent.update {
                Some(update) => format!("{version} → {}", agents::tag(update)),
                None => version,
            }
        }
        None => "Not installed".to_owned(),
    };
    let state = motion::presence(id("state"), Some((shown.busy, text)), window, cx);
    let state = motion::slot(state, |(busy, text)| {
        if *busy {
            ShimmerText::new("Working").into_any_element()
        } else {
            div()
                .child(SharedString::from(text.clone()))
                .into_any_element()
        }
    });
    let install = (!shown.busy && agent.is_none_or(|agent| agent.update.is_some())).then(|| {
        let tip = if agent.is_some() { "Update" } else { "Install" };
        let (view, device, name) = (view.clone(), shown.device, profile.name.clone());
        outdated::icon(id("install"), IconName::ArrowDown, tip).on_click(move |_, _, cx| {
            let name = name.clone();
            let _ = view.update(cx, |this, cx| this.install_profile(device, name, cx));
        })
    });
    let gear = agent.filter(|_| !shown.busy).map(|_| {
        let (view, device, harness) = (view.clone(), shown.device, profile.id.clone());
        outdated::icon(id("config"), IconName::Settings, "Settings").on_click(
            move |_, window, cx| {
                let harness = harness.clone();
                let Some(remote) = remote(device, cx) else {
                    return;
                };
                let _ = view.update(cx, |this, cx| {
                    this.open_agent_config(harness, remote, window, cx)
                });
            },
        )
    });
    let remove = (!shown.busy).then(|| {
        let (view, device, name) = (view.clone(), shown.device, profile.name.clone());
        outdated::icon(id("remove"), IconName::Trash, "Remove").dropdown(
            Anchor::TopRight,
            move |menu, _, _| {
                let (view, name) = (view.clone(), name.clone());
                menu.item(
                    PopupMenuItem::new("Remove profile").on_click(move |_, _, cx| {
                        let name = name.clone();
                        let _ = view.update(cx, |this, cx| this.remove_profile(device, name, cx));
                    }),
                )
            },
        )
    });

    h_flex()
        .gap_2()
        .min_w_0()
        .text_sm()
        .child(agents::plan(profile.name.clone(), palette, cx))
        .children(shown.place.clone().map(|place| {
            div()
                .min_w_0()
                .truncate()
                .text_color(palette.muted)
                .child(SharedString::from(place))
        }))
        .child(div().flex_1())
        .child(div().text_xs().text_color(palette.muted).child(state))
        .children(install)
        .children(gear)
        .children(remove)
        .into_any_element()
}
