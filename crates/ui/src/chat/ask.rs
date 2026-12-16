use std::collections::{BTreeMap, HashMap};

use acp_room::event::Event;
use agent_client_protocol::v1::schema::{
    CreateElicitationResponse, ElicitationAcceptAction, ElicitationAction, ElicitationContentValue,
    RequestPermissionOutcome, SelectedPermissionOutcome,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::InputState;
use gpui_kit::component::{Disableable, Icon, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Div, Entity, SharedString, Window, div};

use super::Chat;
use crate::style::Palette;
use crate::transcript::{Field, Item};
use crate::{menu, motion};

type Slot = (String, String);

#[derive(Default)]
pub struct Answers {
    picks: HashMap<Slot, Vec<String>>,
    notes: HashMap<Slot, Entity<InputState>>,
}

impl Chat {
    pub(super) fn pending(&self) -> Option<usize> {
        self.transcript.items.iter().rposition(|item| {
            matches!(
                item,
                Item::Permission {
                    answered: false,
                    ..
                } | Item::Question {
                    answered: false,
                    ..
                }
            )
        })
    }

    fn answer(&mut self, id: String, option: String, cx: &mut Context<Self>) {
        if let Some(room) = &self.room {
            room.send(Event::PermissionAnswer {
                id,
                by: self.me(cx),
                outcome: RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(option)),
            });
        }
    }

    fn pick(&mut self, slot: Slot, value: String, multi: bool, cx: &mut Context<Self>) {
        let picked = self.answers.picks.entry(slot).or_default();
        if !multi {
            picked.clear();
            picked.push(value);
        } else if let Some(at) = picked.iter().position(|item| *item == value) {
            picked.remove(at);
        } else {
            picked.push(value);
        }
        cx.notify();
    }

    fn reply(&mut self, id: &str, fields: &[Field], accept: bool, cx: &mut Context<Self>) {
        let Some(room) = &self.room else {
            return;
        };

        let action = if accept {
            let mut content = BTreeMap::new();
            for field in fields {
                let slot = (id.to_owned(), field.key.clone());
                let value = if field.choices.is_empty() {
                    let text = self
                        .answers
                        .notes
                        .get(&slot)
                        .map(|note| note.read(cx).value().trim().to_owned())
                        .unwrap_or_default();
                    (!text.is_empty()).then_some(ElicitationContentValue::String(text))
                } else {
                    let picked = self.answers.picks.get(&slot).cloned().unwrap_or_default();
                    match (field.multi, picked.first()) {
                        (true, Some(_)) => Some(ElicitationContentValue::StringArray(picked)),
                        (false, Some(first)) => {
                            Some(ElicitationContentValue::String(first.clone()))
                        }
                        (_, None) => None,
                    }
                };
                if let Some(value) = value {
                    content.insert(field.key.clone(), value);
                }
            }
            ElicitationAction::Accept(ElicitationAcceptAction::new().content(content))
        } else {
            ElicitationAction::Decline
        };

        room.send(Event::QuestionAnswer {
            id: id.to_owned(),
            by: self.me(cx),
            response: CreateElicitationResponse::new(action),
        });
    }

    pub(super) fn ensure_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for item in &self.transcript.items {
            let Item::Question { id, fields, .. } = item else {
                continue;
            };
            for field in fields.iter().filter(|field| field.choices.is_empty()) {
                let placeholder = field.title.clone().unwrap_or_default();
                self.answers
                    .notes
                    .entry((id.clone(), field.key.clone()))
                    .or_insert_with(|| {
                        cx.new(|cx| menu::field("", window, cx).placeholder(placeholder))
                    });
            }
        }
    }

    pub(super) fn render_ask(
        &self,
        index: usize,
        item: &Item,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        match item {
            Item::Permission {
                id,
                title,
                options,
                answered,
            } => {
                Some(
                    v_flex()
                        .gap_3()
                        .p_4()
                        .rounded_xl()
                        .border_1()
                        .border_color(palette.border)
                        .bg(palette.raised)
                        .child(div().font_semibold().child("Permission requested"))
                        .child(
                            div()
                                .text_sm()
                                .text_color(palette.muted)
                                .child(SharedString::from(title.clone())),
                        )
                        .child(h_flex().gap_2().flex_wrap().children(
                            options.iter().enumerate().map(|(n, option)| {
                                let id = id.clone();
                                let picked = option.option_id.0.to_string();
                                Button::new(("permission", index * 16 + n))
                                    .small()
                                    .when(n == 0, |button| button.primary())
                                    .when(n > 0, |button| button.outline())
                                    .label(SharedString::from(option.name.clone()))
                                    .disabled(*answered)
                                    .when(!*answered, |button| button.cursor_pointer())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.answer(id.clone(), picked.clone(), cx)
                                    }))
                            }),
                        ))
                        .into_any_element(),
                )
            }
            Item::Question {
                id,
                message,
                fields,
                answered,
            } => Some(
                v_flex()
                    .p_4()
                    .rounded_xl()
                    .border_1()
                    .border_color(palette.border)
                    .bg(palette.raised)
                    .child(
                        h_flex()
                            .items_start()
                            .gap_2()
                            .font_semibold()
                            .child(
                                Icon::new(IconName::CircleQuestionMark)
                                    .size_4()
                                    .flex_none()
                                    .mt_0p5(),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(SharedString::from(message.clone())),
                            ),
                    )
                    .children(self.render_question(id, fields, *answered, palette, window, cx))
                    .into_any_element(),
            ),
            _ => None,
        }
    }

    fn render_question(
        &self,
        id: &str,
        fields: &[Field],
        answered: bool,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let done = motion::presence(
            SharedString::from(format!("{id}/answered")),
            answered.then_some(()),
            window,
            cx,
        );
        let form = motion::presence(
            SharedString::from(format!("{id}/form")),
            (!answered).then_some(()),
            window,
            cx,
        );

        done.iter()
            .map(|phase| {
                motion::row(
                    phase,
                    div()
                        .pt_4()
                        .text_sm()
                        .text_color(palette.muted)
                        .child("Answered"),
                )
            })
            .chain(
                form.iter().map(|phase| {
                    motion::row(phase, self.render_form(id, fields, palette, window, cx))
                }),
            )
            .collect()
    }

    fn render_form(
        &self,
        id: &str,
        fields: &[Field],
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut form = v_flex().gap_4().pt_4();

        for field in fields {
            let slot = (id.to_owned(), field.key.clone());

            if field.choices.is_empty() {
                if let Some(note) = self.answers.notes.get(&slot) {
                    form = form.child(menu::editable(note).child(menu::input(
                        note,
                        window,
                        cx,
                        |input| input.small(),
                    )));
                }
                continue;
            }

            form = form.child(self.render_choices(id, field, palette, window, cx));
        }

        let submit_fields = fields.to_vec();
        let submit_id = id.to_owned();
        let skip_id = id.to_owned();

        form.child(
            h_flex()
                .gap_2()
                .child(
                    Button::new(SharedString::from(format!("{id}/submit")))
                        .small()
                        .primary()
                        .label("Submit")
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.reply(&submit_id, &submit_fields, true, cx)
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("{id}/skip")))
                        .small()
                        .ghost()
                        .label("Skip")
                        .cursor_pointer()
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.reply(&skip_id, &[], false, cx)),
                        ),
                ),
        )
    }

    fn render_choices(
        &self,
        id: &str,
        field: &Field,
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let slot = (id.to_owned(), field.key.clone());
        let hover = palette.hover;
        let heading = v_flex()
            .gap_0p5()
            .children(field.title.clone().map(|title| {
                div()
                    .text_xs()
                    .text_color(palette.muted)
                    .child(SharedString::from(title))
            }))
            .children(
                field
                    .description
                    .clone()
                    .map(|text| div().child(SharedString::from(text))),
            );

        let picked = self.answers.picks.get(&slot);
        let rows = field.choices.iter().enumerate().map(|(n, choice)| {
            let on = picked.is_some_and(|picked| picked.contains(&choice.value));
            let multi = field.multi;
            let key = SharedString::from(format!("{id}/{}/{n}", field.key));
            let mark = motion::slot(
                motion::presence(
                    SharedString::from(format!("{key}/mark")),
                    Some(on),
                    window,
                    cx,
                ),
                move |on| {
                    let icon = match (multi, *on) {
                        (true, true) => IconName::SquareCheck,
                        (true, false) => IconName::Square,
                        (false, true) => IconName::CircleDot,
                        (false, false) => IconName::Circle,
                    };
                    Icon::new(icon).size_4().into_any_element()
                },
            );
            let slot = slot.clone();
            let value = choice.value.clone();

            let row = h_flex()
                .id(key.clone())
                .relative()
                .gap_3()
                .px_3()
                .py_2()
                .rounded_lg()
                .border_1()
                .border_color(palette.border)
                .child(motion::highlight(
                    SharedString::from(format!("{key}/on")),
                    on,
                    palette.selected,
                ))
                .child(mark.flex_none())
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(SharedString::from(choice.title.clone()))
                        .children(choice.description.clone().map(|text| {
                            div()
                                .text_sm()
                                .text_color(palette.muted)
                                .child(SharedString::from(text))
                        })),
                )
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.pick(slot.clone(), value.clone(), multi, cx)
                }));

            motion::hovered(key, row, window, cx, move |row, t| row.bg(hover.opacity(t)))
        });

        v_flex().gap_2().child(heading).children(rows)
    }
}
