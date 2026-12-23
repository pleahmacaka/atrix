use std::time::{Duration, Instant};

use acp_room::event::Down;
use acp_room::link::RoomSender;
use atrix_client::{Remote, SessionEntry};
use futures::channel::{mpsc, oneshot};
use futures::future::{Either, select};
use futures::{FutureExt, StreamExt};
use gpui_kit::{AsyncApp, BackgroundExecutor, Context, Pixels, Task};

use super::{Chat, ChatEvent, RELOAD_LIMIT, SETTLE};
use crate::options::Offered;
use crate::transcript::Transcript;

pub type Frames = mpsc::UnboundedReceiver<Down>;

// a session that its host is still creating
pub struct Birth {
    pub made: oneshot::Receiver<SessionEntry>,
    pub options: Offered,
}

impl Chat {
    pub fn launch(&mut self, top: Pixels, cx: &mut Context<Self>) {
        self.launch = Some((top, Instant::now()));
        cx.notify();
    }

    pub fn queue(
        &mut self,
        text: String,
        mentions: Vec<crate::mention::Target>,
        cx: &mut Context<Self>,
    ) {
        let attachments = self.mentioned(mentions, cx);
        if self.room.is_some() {
            self.post(text, attachments, cx);
        } else {
            if attachments.is_empty() {
                let content = [format!("@{} {text}", self.agent()).into()];
                self.transcript.expect(&content);
                self.previewed = true;
                self.relist();
            }
            self.queued = Some((text, attachments));
            cx.notify();
        }
    }

    pub const fn unborn(&self) -> bool {
        self.room.is_none() && self.entry.updated_at.is_none()
    }

    pub(super) fn settle_in(&mut self, entry: SessionEntry, cx: &mut Context<Self>) {
        if entry.id == self.entry.id {
            return;
        }

        self.entry = entry;
        self.keep(cx);
        cx.emit(ChatEvent::Renamed);
    }
}

pub(super) async fn begin(
    made: Option<oneshot::Receiver<SessionEntry>>,
    remote: Remote,
    entry: SessionEntry,
    me: String,
    mcp: bool,
) -> anyhow::Result<(SessionEntry, RoomSender, Frames)> {
    let entry = match made {
        Some(made) => made.await?,
        None => entry,
    };
    let (room, frames) = open(remote, entry.clone(), me, mcp).await?;

    Ok((entry, room, frames))
}

pub(super) async fn open(
    remote: Remote,
    entry: SessionEntry,
    me: String,
    mcp: bool,
) -> anyhow::Result<(RoomSender, Frames)> {
    let (room, mut down) = remote.open(&entry, &me, Some(mcp)).await?;
    let (tx, rx) = mpsc::unbounded();
    tokio::spawn(async move {
        while let Some(frame) = down.recv().await {
            if tx.unbounded_send(frame).is_err() {
                break;
            }
        }
    });

    Ok((room, rx))
}

pub(super) fn settle(frames: Frames, limit: Duration, cx: &AsyncApp) -> Task<(Transcript, Frames)> {
    let executor = cx.background_executor().clone();

    cx.background_executor()
        .spawn(async move { stage(frames, limit, executor).await })
}

async fn stage(
    mut frames: Frames,
    limit: Duration,
    executor: BackgroundExecutor,
) -> (Transcript, Frames) {
    let mut staged = Transcript::default();
    let mut greeted = false;
    let began = Instant::now();
    loop {
        let left = if greeted { limit } else { RELOAD_LIMIT }.saturating_sub(began.elapsed());
        let wait = if greeted && !staged.items.is_empty() {
            SETTLE.min(left)
        } else {
            left
        };
        let mut frame = match select(frames.next(), executor.timer(wait)).await {
            Either::Left((Some(frame), _)) => frame,
            Either::Left((None, _)) | Either::Right(_) => break,
        };
        loop {
            let hello = matches!(frame, Down::Hello { .. });
            greeted |= hello;
            staged.apply(frame);
            if hello && !staged.items.is_empty() {
                return (staged, frames);
            }
            match frames.next().now_or_never() {
                Some(Some(next)) => frame = next,
                _ => break,
            }
        }
    }

    (staged, frames)
}
