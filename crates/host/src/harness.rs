use acp_room::attach;
use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::ConnectionTo;
use agent_client_protocol::v1::schema::{
    Implementation, InitializeRequest, ListSessionsRequest, SessionId, SessionInfo,
    SetSessionTitleRequest,
};
use agent_client_protocol::{Agent, Client, DynConnectTo, Error};
use atrix_client::SessionEntry;

pub(crate) async fn list_all() -> Vec<SessionEntry> {
    let mut seen = Vec::new();
    let mut lists = Vec::new();

    for detected in tackroom::scan(tackroom::HARNESSES.iter()) {
        let id = detected.install.harness.id;
        if seen.contains(&id) || detected.acp_command().is_none() {
            continue;
        }
        seen.push(id);

        let Ok(transport) = attach::spawnable(&detected) else {
            continue;
        };
        lists.push(async move {
            match list(transport).await {
                Ok(sessions) => sessions.into_iter().map(|info| entry(id, info)).collect(),
                Err(error) => {
                    log::warn!("cannot list {id} sessions: {error:#}");
                    Vec::new()
                }
            }
        });
    }

    futures_util::future::join_all(lists)
        .await
        .into_iter()
        .flatten()
        .collect()
}

fn entry(harness: &str, info: SessionInfo) -> SessionEntry {
    SessionEntry {
        harness: harness.to_owned(),
        id: info.session_id.0.to_string(),
        cwd: info.cwd,
        title: info.title,
        updated_at: info.updated_at,
        open: false,
        live: false,
    }
}

pub(crate) async fn retitle(harness: &str, id: &str, title: &str) -> anyhow::Result<()> {
    let transport = attach::spawnable(&attach::find(harness)?)?;
    let request = SetSessionTitleRequest::new(SessionId::new(id), title);

    Client
        .v1()
        .name("atrix")
        .connect_with(transport, async move |cx: ConnectionTo<Agent>| {
            let init = cx
                .send_request(
                    InitializeRequest::new(ProtocolVersion::V1)
                        .client_info(Implementation::new("atrix", env!("CARGO_PKG_VERSION"))),
                )
                .block_task()
                .await?;
            if init.agent_capabilities.session_capabilities.title.is_none() {
                return Err(Error::invalid_request().data("this harness cannot rename sessions"));
            }
            cx.send_request(request).block_task().await?;

            Ok(())
        })
        .await?;

    Ok(())
}

async fn list(transport: DynConnectTo<Client>) -> anyhow::Result<Vec<SessionInfo>> {
    let sessions = Client
        .v1()
        .name("atrix")
        .connect_with(transport, async move |cx: ConnectionTo<Agent>| {
            let init = cx
                .send_request(
                    InitializeRequest::new(ProtocolVersion::V1)
                        .client_info(Implementation::new("atrix", env!("CARGO_PKG_VERSION"))),
                )
                .block_task()
                .await?;
            if init.agent_capabilities.session_capabilities.list.is_none() {
                return Err(Error::invalid_request().data("this harness cannot list its sessions"));
            }

            let mut sessions = Vec::new();
            let mut cursor = None;
            loop {
                let page = cx
                    .send_request(ListSessionsRequest::new().cursor(cursor))
                    .block_task()
                    .await?;
                sessions.extend(page.sessions);
                match page.next_cursor {
                    Some(next) => cursor = Some(next),
                    None => break,
                }
            }

            Ok(sessions)
        })
        .await?;

    Ok(sessions)
}
