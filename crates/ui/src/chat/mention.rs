use std::collections::HashMap;

use agent_client_protocol::v1::schema::ContentBlock;
use atrix_client::history::SessionUri;
use gpui_kit::{AnyElement, App, Context, Window};

use super::Chat;
use super::attach::Attachment;
use crate::compose::suggest::{Key, Suggest};
use crate::mention::{self, Target};
use crate::spawn;

#[derive(Default)]
pub struct Mentions {
    suggest: Suggest,
    excerpts: HashMap<String, Option<String>>,
}

impl Chat {
    fn mention_hits(&self, cx: &App) -> Vec<Target> {
        let own = SessionUri {
            device: self.remote.id.to_string(),
            harness: self.entry.harness.clone(),
            id: self.entry.id.clone(),
        }
        .to_string();

        mention::hits(
            &self.mentions.suggest,
            &self.input.read(cx).value(),
            Some(&own),
            cx,
        )
    }

    pub(super) fn mention_key(
        &mut self,
        key: &str,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut hits = self.mention_hits(cx);

        match self.mentions.suggest.key(key, text, hits.len()) {
            Key::Pass => false,
            Key::Moved => true,
            Key::Pick(ix) => {
                self.mention(hits.swap_remove(ix), window, cx);
                true
            }
        }
    }

    fn mention(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        mention::take_query(&self.input, window, cx);
        let attachments = self.mentioned(vec![target], cx);
        self.attachments.extend(attachments);
        self.keep(cx);
        cx.notify();
    }

    pub(super) fn mentioned(
        &mut self,
        targets: Vec<Target>,
        cx: &mut Context<Self>,
    ) -> Vec<Attachment> {
        targets
            .into_iter()
            .map(|target| {
                self.numbered += 1;
                let attachment = Attachment::new(
                    self.numbered,
                    String::new(),
                    target.entry.label(),
                    target.link(),
                );
                self.fetch(target, cx);
                attachment
            })
            .collect()
    }

    fn fetch(&mut self, target: Target, cx: &mut Context<Self>) {
        let uri = target.uri();
        if self.mentions.excerpts.contains_key(&uri) {
            return;
        }
        self.mentions.excerpts.insert(uri.clone(), None);
        let read = spawn(cx, mention::excerpt(target));

        cx.spawn(async move |this, cx| {
            let text = read.await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                this.mentions.excerpts.insert(uri, Some(text));
                this.flush(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn mentions_ready(
        &mut self,
        attachments: &[Attachment],
        cx: &mut Context<Self>,
    ) -> bool {
        let mut ready = true;

        for uri in attachments.iter().filter_map(|a| mention::uri_of(&a.block)) {
            let uri = uri.to_string();
            match self.mentions.excerpts.get(&uri) {
                Some(Some(_)) => {}
                Some(None) => ready = false,
                None => {
                    if let Some(target) = mention::find(&uri, cx) {
                        self.fetch(target, cx);
                        ready = false;
                    }
                }
            }
        }

        ready
    }

    pub(super) fn blocks_of(&mut self, attachment: Attachment, cx: &App) -> Vec<ContentBlock> {
        let Some(uri) = mention::uri_of(&attachment.block) else {
            return vec![attachment.block];
        };

        let excerpt = self
            .mentions
            .excerpts
            .remove(&uri.to_string())
            .flatten()
            .unwrap_or_default();
        let device = self.remote.id.to_string();
        let embeds = self.entry.embeds || mention::embeds(&device, &self.entry.harness, cx);

        mention::blocks(attachment.block, &excerpt, embeds)
    }

    pub(super) fn render_mentions(
        &self,
        shown: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let hits = if shown {
            self.mention_hits(cx)
        } else {
            Vec::new()
        };

        mention::render(
            &self.mentions.suggest,
            hits,
            self.inset(),
            window,
            cx,
            Self::mention,
        )
    }
}
