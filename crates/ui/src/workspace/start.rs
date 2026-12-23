use atrix_client::SessionEntry;
use gpui_kit::{AppContext, Context, Entity, Window};

use super::{MOBILE, Page, Workspace};
use crate::compose::{Compose, ComposeEvent, Start};

impl Workspace {
    pub(super) fn ensure_compose(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<Compose> {
        if let Some(compose) = &self.compose {
            return compose.clone();
        }

        let places = self.places(cx);
        let compose = cx.new(|cx| Compose::new(places, 0, window, cx));
        self.compose_subscription = Some(cx.subscribe_in(
            &compose,
            window,
            |this, compose, event, window, cx| match event {
                ComposeEvent::Back => this.show(Page::Home, cx),
                ComposeEvent::Call => {
                    if let Page::Chat(chat) = &this.page {
                        chat.update(cx, |chat, cx| chat.start_call(cx));
                    }
                }
                ComposeEvent::Started(start) => this.begin(compose, start, window, cx),
                ComposeEvent::Refused(place, entry) => {
                    this.refused(compose, *place, entry, window, cx);
                }
            },
        ));
        self.compose = Some(compose.clone());

        compose
    }

    fn begin(
        &mut self,
        compose: &Entity<Compose>,
        start: &Start,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let top = compose.read(cx).card_top();
        compose.update(cx, |compose, cx| compose.clear(window, cx));

        self.birth = start.birth.take();
        self.select(start.place, start.entry.clone(), window, cx);
        self.birth = None;
        if let Page::Chat(chat) = &self.page {
            chat.update(cx, |chat, cx| {
                if let Some(top) = top {
                    chat.launch(top, cx);
                }
                chat.queue(start.text.clone(), start.mentions.clone(), cx);
                if !MOBILE {
                    chat.focus(window, cx);
                }
            });
        }
        self.refresh(cx);
    }

    fn refused(
        &mut self,
        compose: &Entity<Compose>,
        place: usize,
        entry: &SessionEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        compose.update(cx, |compose, cx| compose.recover(window, cx));
        let Some(key) = self.session_key(place, entry) else {
            return;
        };
        let shown = matches!(&self.page, Page::Chat(chat) if chat.read(cx).key() == key);
        if let Some(chat) = self.pane_of(&key, cx) {
            self.drop_chat(&chat, window, cx);
        }
        self.recent.retain(|chat| chat.read(cx).key() != key);
        if shown {
            self.new_session(window, cx);
        }
    }
}
