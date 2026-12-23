use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{self, InputEvent, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyElement, App, Context, Div, Entity, Hsla, SharedString, Stateful, Subscription,
    Window, div, rems,
};

use super::MOBILE;
use super::preferences::{Filter, child_row, failure, group, nest, row};
use crate::grain::grain;
use crate::menu::{self, Dropdown};
use crate::motion;
use crate::privacy;
use crate::settings::{Blur, Settings};
use crate::style::Palette;

pub(super) const TITLES: [&str; 4] = [
    "Blur while sharing",
    "Blurred area",
    "PIN",
    "Lock when idle",
];

const AREAS: [(Blur, &str); 3] = [
    (Blur::Everything, "Everything"),
    (Blur::Sidebar, "Sidebar"),
    (Blur::Content, "Content"),
];

const IDLE: [Option<u32>; 6] = [None, Some(1), Some(5), Some(10), Some(15), Some(30)];

pub(super) fn veiled(cx: &App) -> (bool, bool) {
    let settings = Settings::get(cx);
    let on = !MOBILE && settings.share_blur && privacy::sharing(cx);

    (on && settings.blur.sidebar(), on && settings.blur.content())
}

pub(super) fn veil(
    id: &'static str,
    on: bool,
    content: impl IntoElement,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let palette = Palette::of(cx);
    let (hovered, track) = motion::hovering(id, window, cx);
    let cover = Hsla {
        a: 1.,
        ..palette.panel
    };
    let shown = motion::presence(
        SharedString::from(format!("{id}/cover")),
        (on && !hovered).then_some(()),
        window,
        cx,
    );

    div()
        .id(id)
        .relative()
        .size_full()
        .on_hover(track)
        .child(content)
        .children(shown.last().map(|phase| {
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(cover)
                .opacity(phase.level)
                .child(grain(0.12))
                .child(
                    Icon::new(IconName::EyeOff)
                        .size_6()
                        .text_color(palette.muted),
                )
        }))
}

pub(super) fn section(window: &mut Window, cx: &mut App) -> AnyElement {
    window
        .use_keyed_state("settings-privacy", cx, PrivacySettings::new)
        .into_any_element()
}

struct PrivacySettings {
    pin: Entity<InputState>,
    editing: bool,
    failed: bool,
    _subscription: Subscription,
}

impl PrivacySettings {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let pin = cx.new(|cx| menu::field("PIN", window, cx).masked(true));
        let subscription = cx.subscribe_in(&pin, window, |this, _, event, window, cx| {
            if let InputEvent::Change = event {
                this.typed(window, cx);
            }
        });

        Self {
            pin,
            editing: false,
            failed: false,
            _subscription: subscription,
        }
    }

    fn typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.pin.read(cx).value();
        let pin = privacy::digits(&typed);
        if pin != typed.as_ref() {
            self.pin
                .update(cx, |field, cx| field.set_value(pin, window, cx));
            return;
        }
        if !privacy::valid(&pin) {
            return;
        }

        let hashed = cx.background_spawn(async move { privacy::hash(&pin) });
        cx.spawn_in(window, async move |this, cx| {
            let hash = hashed.await;
            let _ = this.update_in(cx, |this, window, cx| this.keep(hash, window, cx));
        })
        .detach();
    }

    fn keep(&mut self, hash: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editing {
            return;
        }
        if hash.is_none() {
            self.failed = true;
            cx.notify();
            return;
        }

        Settings::change(window, cx, |settings| settings.pin = hash);
        self.close(window, cx);
    }

    fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = true;
        self.pin.update(cx, |field, cx| field.focus(window, cx));
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = false;
        self.failed = false;
        self.pin
            .update(cx, |field, cx| field.set_value("", window, cx));
        cx.notify();
    }

    fn pin_controls(&self, set: bool, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let modes = motion::presence("privacy-pin", Some(self.editing), window, cx);

        motion::slot(modes, |editing| {
            if *editing {
                return h_flex()
                    .gap_2()
                    .child(
                        div()
                            .w(rems(6.))
                            .capture_action(cx.listener(|this, _: &input::Escape, window, cx| {
                                this.close(window, cx);
                            }))
                            .child(menu::input(&self.pin, window, cx, |input| input.small())),
                    )
                    .child(
                        Button::new("pin-cancel")
                            .small()
                            .ghost()
                            .label("Cancel")
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                    )
                    .into_any_element();
            }

            h_flex()
                .gap_2()
                .when(set, |row| {
                    row.child(
                        Button::new("pin-remove")
                            .small()
                            .ghost()
                            .label("Remove")
                            .cursor_pointer()
                            .on_click(|_, window, cx| {
                                Settings::change(window, cx, |settings| {
                                    settings.pin = None;
                                    settings.lock_minutes = None;
                                    settings.locked = false;
                                });
                            }),
                    )
                })
                .child(
                    Button::new("pin-edit")
                        .small()
                        .outline()
                        .label(if set { "Change" } else { "Set" })
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| this.edit(window, cx))),
                )
                .into_any_element()
        })
    }
}

impl Render for PrivacySettings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let settings = Settings::get(cx);
        let (blur, area, set, minutes) = (
            settings.share_blur,
            settings.blur,
            settings.pin.is_some(),
            settings.lock_minutes,
        );
        let filter = Filter::default();

        let switch = row("Blur while sharing").child(
            Switch::new("share-blur")
                .checked(blur)
                .cursor_pointer()
                .on_click(|checked: &bool, window, cx| {
                    let checked = *checked;
                    Settings::change(window, cx, |settings| settings.share_blur = checked);
                }),
        );
        let areas = child_row("Blurred area")
            .child(picker("blur-area", &AREAS, area))
            .into_any_element();
        let sharing = nest(
            &filter,
            ("Blur while sharing", switch),
            blur,
            vec![("Blurred area", areas)],
            &palette,
            window,
            cx,
        );

        let pin = row("PIN").child(self.pin_controls(set, window, cx));
        let idle: Vec<_> = IDLE
            .iter()
            .map(|&value| (value, idle_label(value)))
            .collect();
        let idle = child_row("Lock when idle")
            .child(picker("lock-idle", &idle, minutes))
            .into_any_element();
        let lock = v_flex()
            .child(nest(
                &filter,
                ("PIN", pin),
                set,
                vec![("Lock when idle", idle)],
                &palette,
                window,
                cx,
            ))
            .child(failure(
                "privacy-pin-failed",
                self.failed
                    .then(|| SharedString::from("Cannot save the PIN. Try again.")),
                &palette,
                window,
                cx,
            ));

        v_flex()
            .child(group(
                "privacy-sharing",
                true,
                &palette,
                sharing,
                window,
                cx,
            ))
            .child(group("privacy-lock", true, &palette, lock, window, cx))
    }
}

trait Choice: Copy + PartialEq + 'static {
    fn apply(self, settings: &mut Settings);
}

impl Choice for Blur {
    fn apply(self, settings: &mut Settings) {
        settings.blur = self;
    }
}

impl Choice for Option<u32> {
    fn apply(self, settings: &mut Settings) {
        settings.lock_minutes = self;
    }
}

fn picker<T: Choice, L: Into<SharedString> + Clone + 'static>(
    id: &'static str,
    choices: &[(T, L)],
    current: T,
) -> impl IntoElement {
    let label = choices
        .iter()
        .find(|(value, _)| *value == current)
        .map(|(_, label)| label.clone().into())
        .unwrap_or_default();
    let choices = choices.to_vec();

    Button::new(id)
        .small()
        .outline()
        .label(label)
        .dropdown_caret(true)
        .cursor_pointer()
        .dropdown(Anchor::TopRight, move |menu, _, _| {
            choices.iter().fold(menu, |menu, (value, label)| {
                let value = *value;
                menu.item(
                    menu::item(label.clone())
                        .checked(value == current)
                        .on_click(move |_, window, cx| {
                            Settings::change(window, cx, |settings| value.apply(settings));
                        }),
                )
            })
        })
}

fn idle_label(minutes: Option<u32>) -> SharedString {
    match minutes {
        None => "Off".into(),
        Some(1) => "1 minute".into(),
        Some(minutes) => format!("{minutes} minutes").into(),
    }
}
