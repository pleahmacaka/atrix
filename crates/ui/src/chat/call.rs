use gpui_kit::Context;

use super::Chat;
use crate::transcript::Item;

impl Chat {
    pub(crate) fn start_call(&mut self, cx: &mut Context<Self>) {
        self.call.update(cx, |call, cx| call.start(cx));
    }

    pub(crate) fn running(&self) -> bool {
        self.transcript.running
    }

    pub(crate) fn say(&mut self, text: String, cx: &mut Context<Self>) -> bool {
        if self.room.is_none() || self.transcript.running || text.is_empty() {
            return false;
        }
        self.post(text, Vec::new(), cx);

        true
    }

    pub(crate) fn spoken_reply(&self) -> String {
        let items = &self.transcript.items;
        let start = items
            .iter()
            .rposition(|item| matches!(item, Item::User(_)))
            .map_or(0, |ix| ix + 1);

        items[start..]
            .iter()
            .filter_map(|item| match item {
                Item::Agent { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    }
}
