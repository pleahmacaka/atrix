use atrix_client::{Remote, SessionEntry, history};
use gpui_kit::Context;

use super::Chat;
use super::blocks::starts;
use crate::spawn;
use crate::transcript::{Item, Transcript};

impl Chat {
    // the newest part is small, so it is on screen while the whole history is still on its way
    pub(super) fn glance(remote: Remote, entry: SessionEntry, cx: &mut Context<Self>) {
        let found = spawn(cx, async move {
            let updates = history::latest(&remote, &entry).await?;

            anyhow::Ok(updates.map(Transcript::of))
        });

        cx.spawn(async move |this, cx| {
            let staged = match found.await {
                Ok(Ok(Some(staged))) if !staged.items.is_empty() => staged,
                Ok(Err(error)) => {
                    log::debug!("cannot show the newest messages early: {error:#}");
                    return;
                }
                _ => return,
            };
            let _ = this.update(cx, |this, cx| {
                if this.opened.is_none() && this.transcript.items.is_empty() {
                    this.swap(staged, cx);
                    this.partial = true;
                }
            });
        })
        .detach();
    }

    pub(super) fn adopt(&mut self, mut staged: Transcript, cx: &mut Context<Self>) {
        self.partial = false;
        let answered = (staged.items.iter()).any(|item| matches!(item, Item::User(_)));
        if staged.items.is_empty() || (self.transcript.waiting() && !answered) {
            staged.inherit(&mut self.transcript);
        }
        if staged.options.is_empty() {
            staged.options = self.transcript.options.clone();
        }
        if !self.extend(&mut staged) {
            self.swap(staged, cx);
            return;
        }

        self.swap(staged, cx);
        self.mark();
        self.refind(0);
    }

    fn extend(&mut self, staged: &mut Transcript) -> bool {
        let shown = &self.transcript.items;
        let Some(added) = staged.items.len().checked_sub(shown.len()) else {
            return false;
        };
        // the first shown item can be the end of a longer one
        let same = (staged.items[added..].iter())
            .zip(shown)
            .skip(1)
            .all(|(new, old)| new == old);
        let blocks = starts(&staged.items);
        let more = blocks.len().checked_sub(self.blocks.len());
        let (true, false, Some(more)) = (same, shown.is_empty(), more) else {
            return false;
        };

        self.list.splice(0..0, more);
        self.list.remeasure_items(more..more + 1);
        self.blocks = blocks;
        self.extent = staged.items.len();
        self.open = self.open.iter().map(|ix| ix + added).collect();
        self.earlier = (self.earlier.iter())
            .map(|(ix, shown)| (ix + added, *shown))
            .collect();
        staged.take_dirty();

        true
    }
}
