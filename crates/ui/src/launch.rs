use atrix_client::{Remote, SessionEntry};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::shimmer::ShimmerText;
use gpui_kit::component::{Disableable, Icon, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, EventEmitter, PathPromptOptions, SharedString, Window, div, rems};

use crate::spawn;
use crate::style::Palette;
use crate::workspace::header;
use crate::{menu, motion};

const FAILED: &str = "Cannot start a session. Check the folder path and try again.";

pub enum LaunchEvent {
    Started(usize, Box<SessionEntry>),
    Back,
}

pub struct Place {
    pub remote: Remote,
    pub folders: Vec<String>,
}

enum Harnesses {
    Loading,
    Failed,
    Ready(Vec<String>),
}

pub struct Launch {
    places: Vec<Place>,
    place: usize,
    harnesses: Harnesses,
    harness: Option<String>,
    folder: Entity<InputState>,
    busy: bool,
    note: Option<SharedString>,
    back: bool,
}

impl EventEmitter<LaunchEvent> for Launch {}

impl Launch {
    pub fn new(
        places: Vec<Place>,
        place: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let folder = cx.new(|cx| menu::field("Folder path", window, cx));
        let mut launch = Self {
            places,
            place: 0,
            harnesses: Harnesses::Loading,
            harness: None,
            folder,
            busy: false,
            note: None,
            back: false,
        };
        launch.pick_place(place, window, cx);

        launch
    }

    pub fn set_back(&mut self, back: bool) {
        self.back = back;
    }

    fn pick_place(&mut self, place: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(remote) = self.places.get(place).map(|place| place.remote.clone()) else {
            return;
        };

        self.place = place;
        self.harnesses = Harnesses::Loading;
        self.harness = None;
        self.note = None;
        let recent = self.places[place]
            .folders
            .first()
            .cloned()
            .unwrap_or_default();
        self.folder
            .update(cx, |input, cx| input.set_value(recent, window, cx));
        cx.notify();

        let listed = spawn(cx, async move { remote.harnesses().await });
        cx.spawn(async move |this, cx| {
            let Ok(listed) = listed.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if this.place != place {
                    return;
                }
                match listed {
                    Ok(harnesses) => {
                        this.harness = harnesses.first().cloned();
                        this.harnesses = Harnesses::Ready(harnesses);
                    }
                    Err(error) => {
                        log::warn!("cannot list harnesses: {error:#}");
                        this.harnesses = Harnesses::Failed;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn browse(&mut self, window: &Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Select folder".into()),
        });

        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.folder.update(cx, |input, cx| {
                    input.set_value(path.display().to_string(), window, cx)
                });
            });
        })
        .detach();
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        let folder = self.folder.read(cx).value().trim().to_owned();
        let (Some(harness), Some(place)) = (self.harness.clone(), self.places.get(self.place))
        else {
            return;
        };
        if folder.is_empty() || self.busy {
            return;
        }

        let remote = place.remote.clone();
        let place = self.place;
        self.busy = true;
        self.note = None;
        cx.notify();

        let created = spawn(cx, async move { remote.create(&harness, &folder).await });
        cx.spawn(async move |this, cx| {
            let Ok(created) = created.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match created {
                    Ok(entry) => cx.emit(LaunchEvent::Started(place, Box::new(entry))),
                    Err(error) => {
                        log::warn!("cannot start a session: {error:#}");
                        this.note = Some(FAILED.into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn section(title: &'static str, palette: &Palette) -> gpui_kit::Div {
    v_flex()
        .gap_2()
        .child(div().text_sm().text_color(palette.muted).child(title))
}

impl Render for Launch {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let local = self
            .places
            .get(self.place)
            .is_some_and(|place| place.remote.local.is_some());
        let folders = self
            .places
            .get(self.place)
            .map(|place| place.folders.clone())
            .unwrap_or_default();

        let devices = h_flex()
            .flex_wrap()
            .gap_2()
            .children(self.places.iter().enumerate().map(|(index, place)| {
                Button::new(("place", index))
                    .small()
                    .outline()
                    .icon(Icon::new(IconName::Monitor))
                    .label(SharedString::from(place.remote.name.clone()))
                    .when(index == self.place, |button| button.primary())
                    .cursor_pointer()
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.pick_place(index, window, cx)),
                    )
            }));

        let stage = match &self.harnesses {
            Harnesses::Loading => 0usize,
            Harnesses::Failed => 1,
            Harnesses::Ready(_) => 2,
        };
        let harnesses = match &self.harnesses {
            Harnesses::Loading => div()
                .text_sm()
                .text_color(palette.muted)
                .child(ShimmerText::new("Loading harnesses"))
                .into_any_element(),
            Harnesses::Failed => div()
                .text_sm()
                .text_color(palette.muted)
                .child("Cannot reach this device. Make sure Atrix is running on it.")
                .into_any_element(),
            Harnesses::Ready(list) if list.is_empty() => div()
                .text_sm()
                .text_color(palette.muted)
                .child("No harness is installed on this device.")
                .into_any_element(),
            Harnesses::Ready(list) => h_flex()
                .flex_wrap()
                .gap_2()
                .children(list.iter().enumerate().map(|(index, harness)| {
                    let picked = harness.clone();
                    let logo = crate::assets::logo(harness).map(|path| Icon::empty().path(path));
                    Button::new(("harness", index))
                        .small()
                        .outline()
                        .when_some(logo, |button, logo| button.icon(logo))
                        .label(SharedString::from(harness.clone()))
                        .when(self.harness.as_ref() == Some(harness), |button| {
                            button.primary()
                        })
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.harness = Some(picked.clone());
                            cx.notify();
                        }))
                }))
                .into_any_element(),
        };

        let recent = v_flex().children(folders.into_iter().take(6).enumerate().map(
            |(index, folder)| {
                let path = folder.clone();
                h_flex()
                    .id(("folder", index))
                    .gap_2()
                    .px_2()
                    .h_8()
                    .rounded_md()
                    .text_sm()
                    .text_color(palette.muted)
                    .hover(|row| row.bg(palette.hover).text_color(palette.text))
                    .child(Icon::new(IconName::Folder).size_4())
                    .child(div().min_w_0().truncate().child(SharedString::from(folder)))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let path = path.clone();
                        this.folder
                            .update(cx, |input, cx| input.set_value(path, window, cx));
                    }))
            },
        ));

        let ready = self.harness.is_some() && !self.folder.read(cx).value().trim().is_empty();

        let start = Button::new("start")
            .primary()
            .label(if self.busy {
                "Starting session"
            } else {
                "Start session"
            })
            .loading(self.busy)
            .disabled(!ready || self.busy)
            .when(ready && !self.busy, |button| button.cursor_pointer())
            .on_click(cx.listener(|this, _, _, cx| this.start(cx)));
        let note = self.note.clone().map(|note| {
            motion::fade(
                div()
                    .text_sm()
                    .text_color(palette.muted)
                    .child(note.clone()),
                SharedString::from(format!("note/{note}")),
            )
        });
        let (inline, footer) = if self.back {
            let footer = v_flex()
                .flex_none()
                .px_4()
                .pt_2()
                .pb_4()
                .gap_2()
                .children(note)
                .child(start.large().w_full().h_12());
            (None, Some(footer))
        } else {
            let inline = h_flex().gap_3().child(start.small()).children(note);
            (Some(inline), None)
        };

        v_flex()
            .size_full()
            .child(header(
                h_flex()
                    .gap_2()
                    .when(self.back, |row| {
                        row.child(
                            Button::new("back")
                                .ghost()
                                .small()
                                .icon(Icon::new(IconName::ArrowLeft))
                                .cursor_pointer()
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(LaunchEvent::Back))),
                        )
                    })
                    .child(div().font_semibold().child("New session")),
            ))
            .child(
                v_flex()
                    .id("launch")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        v_flex()
                            .w_full()
                            .max_w(rems(40.))
                            .mx_auto()
                            .when(self.back, |column| column.px_4())
                            .when(!self.back, |column| column.px_6())
                            .py_4()
                            .gap_6()
                            .child(section("Device", &palette).child(devices))
                            .child(
                                section("Harness", &palette).child(motion::fade(
                                    div().child(harnesses),
                                    ("harnesses", stage),
                                )),
                            )
                            .child(
                                section("Folder", &palette)
                                    .child(
                                        h_flex()
                                            .gap_2()
                                            .child(
                                                menu::editable(&self.folder)
                                                    .flex_1()
                                                    .child(Input::new(&self.folder).small()),
                                            )
                                            .when(local, |row| {
                                                row.child(
                                                    Button::new("browse")
                                                        .small()
                                                        .outline()
                                                        .label("Browse")
                                                        .cursor_pointer()
                                                        .on_click(cx.listener(
                                                            |this, _, window, cx| {
                                                                this.browse(window, cx)
                                                            },
                                                        )),
                                                )
                                            }),
                                    )
                                    .child(motion::rise(recent, ("recent", self.place))),
                            )
                            .children(inline),
                    ),
            )
            .children(footer)
    }
}
