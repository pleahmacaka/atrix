use std::collections::{BTreeMap, HashMap};

use acp_room::event::Event;
use agent_client_protocol::v1::schema::{
    CreateElicitationResponse, ElicitationAcceptAction, ElicitationAction, ElicitationContentValue,
    PermissionOption, RequestPermissionOutcome, SelectedPermissionOutcome,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::InputState;
use gpui_kit::component::{Disableable, Icon, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Div, Entity, SharedString, Window, div, relative, rems};

use super::Chat;
use crate::style::Palette;
use crate::touch::{MOBILE, Touch};
use crate::transcript::{Field, Item};
use crate::{menu, motion, smooth};

type Slot = (String, String);

#[derive(Default)]
pub struct Answers {
    picks: HashMap<Slot, Vec<String>>,
    notes: HashMap<Slot, Entity<InputState>>,
}

impl Chat {
    pub(super) fn pending(&self) -> Option<usize> {
        self.transcript.pending()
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
        for item in self.transcript.unanswered() {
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
    ) -> AnyElement {
        let (body, actions) = match item {
            Item::Permission {
                id, title, options, ..
            } => (
                permission(title, palette),
                self.render_options(index, id, options, false, cx),
            ),
            Item::Question {
                id,
                message,
                fields,
                ..
            } => (
                v_flex()
                    .gap_3()
                    .children((!message.is_empty()).then(|| heading(message)))
                    .children(self.render_fields(id, fields, palette, window, cx)),
                self.render_submit(id, fields, cx),
            ),
            _ => return div().into_any_element(),
        };
        let body = div()
            .id(("ask", index))
            .min_h_0()
            .overflow_y_scroll()
            .px_4()
            .child(body);

        card(palette)
            .max_h(rems(26.))
            .shadow_md()
            .child(smooth::region(("ask-scroll", index), body, window, cx).surface(palette.raised))
            .child(actions.flex_none().px_4().pt_3())
            .into_any_element()
    }

    pub(super) fn render_answered(
        &self,
        index: usize,
        item: &Item,
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match item {
            Item::Permission {
                id, title, options, ..
            } => card(palette)
                .px_4()
                .gap_3()
                .child(permission(title, palette))
                .child(self.render_options(index, id, options, true, cx))
                .into_any_element(),
            Item::Question {
                message, replies, ..
            } => {
                let muted = palette.muted;

                card(palette)
                    .px_4()
                    .gap_2()
                    .children((!message.is_empty()).then(|| heading(message)))
                    .children(replies.iter().map(|reply| {
                        h_flex()
                            .items_start()
                            .gap_3()
                            .text_sm()
                            .children(reply.title.clone().map(|title| {
                                div()
                                    .flex_none()
                                    .max_w(relative(0.4))
                                    .text_color(muted)
                                    .child(SharedString::from(title))
                            }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(SharedString::from(reply.text.clone())),
                            )
                    }))
                    .when(replies.is_empty(), |card| {
                        card.child(div().text_sm().text_color(muted).child("Skipped"))
                    })
                    .into_any_element()
            }
            _ => div().into_any_element(),
        }
    }

    fn render_options(
        &self,
        index: usize,
        id: &str,
        options: &[PermissionOption],
        answered: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        h_flex()
            .gap_2()
            .flex_wrap()
            .children(options.iter().enumerate().map(|(n, option)| {
                let id = id.to_owned();
                let picked = option.option_id.0.to_string();

                Button::new(("permission", index * 16 + n))
                    .small()
                    .press()
                    .when(n == 0, |button| button.primary())
                    .when(n > 0, |button| button.outline())
                    .label(SharedString::from(option.name.clone()))
                    .disabled(answered)
                    .when(!answered, |button| button.cursor_pointer())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.answer(id.clone(), picked.clone(), cx)
                    }))
            }))
    }

    fn render_submit(&self, id: &str, fields: &[Field], cx: &mut Context<Self>) -> Div {
        let submit_fields = fields.to_vec();
        let submit_id = id.to_owned();
        let skip_id = id.to_owned();

        h_flex()
            .gap_2()
            .child(
                Button::new(SharedString::from(format!("{id}/submit")))
                    .small()
                    .press()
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
                    .press()
                    .ghost()
                    .label("Skip")
                    .cursor_pointer()
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.reply(&skip_id, &[], false, cx)),
                    ),
            )
    }

    fn render_fields(
        &self,
        id: &str,
        fields: &[Field],
        palette: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        fields
            .iter()
            .filter_map(|field| {
                if !field.choices.is_empty() {
                    let choices = self.render_choices(id, field, palette, window, cx);
                    return Some(choices.into_any_element());
                }
                let slot = (id.to_owned(), field.key.clone());
                let note = self.answers.notes.get(&slot)?;

                let input = menu::input(note, window, cx, |input| {
                    if MOBILE { input.large() } else { input.small() }
                });

                Some(menu::editable(note).child(input).into_any_element())
            })
            .collect()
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
                .gap_2p5()
                .px_2p5()
                .py_1p5()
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

        v_flex()
            .gap_2()
            .child(heading)
            .child(v_flex().gap_1().children(rows))
    }
}

fn card(palette: &Palette) -> Div {
    v_flex()
        .py_3()
        .rounded_xl()
        .border_1()
        .border_color(palette.border)
        .bg(palette.raised)
}

fn permission(title: &str, palette: &Palette) -> Div {
    v_flex()
        .gap_3()
        .child(div().font_semibold().child("Permission requested"))
        .child(
            div()
                .text_sm()
                .text_color(palette.muted)
                .child(SharedString::from(title.to_owned())),
        )
}

fn heading(message: &str) -> Div {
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
                .child(SharedString::from(message.to_owned())),
        )
}
