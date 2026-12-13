use gpui_kit::{Context, Window};
use serde::{Deserialize, Serialize};

use super::Chat;
use super::attach::Attachment;
use crate::draft;

#[derive(Serialize, Deserialize)]
struct Draft {
    text: String,
    numbered: usize,
    attachments: Vec<Attachment>,
}

impl Chat {
    fn draft_key(&self) -> String {
        let (remote, harness, id) = self.key();
        format!("{remote}-{harness}-{id}")
    }

    pub(super) fn restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = draft::load::<Draft>(&self.draft_key(), cx) else {
            return;
        };
        self.numbered = draft.numbered;
        self.attachments = draft
            .attachments
            .into_iter()
            .map(Attachment::revive)
            .collect();
        self.input
            .update(cx, |input, cx| input.set_value(draft.text, window, cx));
    }

    pub(super) fn keep(&mut self, cx: &mut Context<Self>) {
        self.kept = draft::keep(&self.draft_key(), cx, |this: &Self, cx| {
            let text = this.input.read(cx).value().to_string();
            (!text.trim().is_empty() || !this.attachments.is_empty()).then(|| Draft {
                text,
                numbered: this.numbered,
                attachments: this.attachments.clone(),
            })
        });
    }
}
