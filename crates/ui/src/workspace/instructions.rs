use acp_room::attach::prompt::INTRO;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::{Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, Subscription, Window};

use super::MOBILE;
use super::preferences::{label, reveal};
use crate::motion;
use crate::settings::Settings;
use crate::style::{self, Palette};
use crate::voice::call::INSTRUCTION;

pub(super) const TITLES: [&str; 2] = ["Chat room", "Voice call"];

#[derive(Clone, Copy, PartialEq)]
enum Field {
    Room,
    Call,
}

impl Field {
    fn default(self) -> &'static str {
        match self {
            Self::Room => INTRO,
            Self::Call => INSTRUCTION,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Room => TITLES[0],
            Self::Call => TITLES[1],
        }
    }

    fn slot(self, settings: &mut Settings) -> &mut Option<String> {
        match self {
            Self::Room => &mut settings.intro,
            Self::Call => &mut settings.voice_instruction,
        }
    }

    fn value(self, settings: &Settings) -> Option<&str> {
        match self {
            Self::Room => settings.intro.as_deref(),
            Self::Call => settings.voice_instruction.as_deref(),
        }
    }

    fn current(self, cx: &App) -> String {
        self.value(Settings::get(cx))
            .unwrap_or(self.default())
            .to_owned()
    }

    fn custom(self, cx: &App) -> bool {
        self.value(Settings::get(cx)).is_some()
    }
}

pub struct Instructions {
    room: Entity<TextareaState>,
    call: Entity<TextareaState>,
    _subscriptions: [Subscription; 2],
}

impl Instructions {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut area = |field: Field| {
            let text = field.current(cx);
            let area = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(3, 12)
                    .default_value(text)
            });
            let subscription = cx.subscribe(&area, move |_, area, event, cx| {
                if let InputEvent::Change = event {
                    let text = area.read(cx).value().trim().to_owned();
                    let value = (!text.is_empty() && text != field.default()).then_some(text);
                    Settings::store(cx, |settings| *field.slot(settings) = value);
                    cx.notify();
                }
            });

            (area, subscription)
        };
        let (room, heard_room) = area(Field::Room);
        let (call, heard_call) = area(Field::Call);

        Self {
            room,
            call,
            _subscriptions: [heard_room, heard_call],
        }
    }

    fn area(&self, field: Field) -> &Entity<TextareaState> {
        match field {
            Field::Room => &self.room,
            Field::Call => &self.call,
        }
    }

    fn reset(&mut self, field: Field, window: &mut Window, cx: &mut Context<Self>) {
        Settings::store(cx, |settings| *field.slot(settings) = None);
        self.area(field).update(cx, |area, cx| {
            area.set_value(field.default(), window, cx);
        });
        cx.notify();
    }

    fn render_field(
        &self,
        field: Field,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let custom = field.custom(cx);
        let reset = motion::presence(
            ("instructions-reset", field as usize),
            custom.then_some(()),
            window,
            cx,
        );

        v_flex()
            .pb_4()
            .gap_1p5()
            .child(
                h_flex()
                    .h_7()
                    .justify_between()
                    .items_center()
                    .child(label(field.title()))
                    .child(motion::slot(reset, |_| {
                        Button::new(("instructions-reset", field as usize))
                            .ghost()
                            .xsmall()
                            .label("Reset")
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.reset(field, window, cx);
                            }))
                            .into_any_element()
                    })),
            )
            .child(Textarea::new(self.area(field)).text_sm())
            .into_any_element()
    }
}

impl Render for Instructions {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let voice = !MOBILE && Settings::get(cx).voice;
        let call = self.render_field(Field::Call, window, cx);

        style::card(&Palette::of(cx))
            .pt_2()
            .child(self.render_field(Field::Room, window, cx))
            .child(reveal("instructions-call", voice, call, window, cx))
    }
}

pub(super) fn section(window: &mut Window, cx: &mut App) -> AnyElement {
    window
        .use_keyed_state("settings-instructions", cx, Instructions::new)
        .into_any_element()
}
