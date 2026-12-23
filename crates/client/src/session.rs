use acp_room::event::Down;
use acp_room::link::RoomSender;
use agent_client_protocol::v1::schema::SessionConfigOption;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::{Remote, SessionEntry, missing};

#[derive(Serialize, Deserialize)]
pub struct Status {
    pub awake: bool,
    pub ready: bool,
    pub running: bool,
    pub options: Vec<SessionConfigOption>,
}

impl Remote {
    pub async fn live(
        &self,
        entry: &SessionEntry,
        mcp: Option<bool>,
    ) -> anyhow::Result<(RoomSender, UnboundedReceiver<Down>)> {
        self.tune(entry, mcp, None).await
    }

    // None means that the device is too old to answer
    pub async fn status(&self, entry: &SessionEntry) -> anyhow::Result<Option<Status>> {
        let params = [("harness", entry.harness.as_str()), ("id", &entry.id)];

        match self.poll("status", &params).await {
            Ok(answer) => Ok(Some(serde_json::from_str(&answer)?)),
            Err(error) if missing(&error) => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub async fn entry(&self, harness: &str, id: &str) -> anyhow::Result<Option<SessionEntry>> {
        match self
            .poll("entry", &[("harness", harness), ("id", id)])
            .await
        {
            Ok(answer) => Ok(serde_json::from_str(&answer)?),
            Err(error) if missing(&error) => Ok(self
                .sessions()
                .await?
                .into_iter()
                .find(|entry| entry.harness == harness && entry.id == id)),
            Err(error) => Err(error),
        }
    }
}
