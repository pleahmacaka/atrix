use std::sync::Arc;

use anyhow::Context;
use atrix_client::{DENIED, Member, Remote};
use iroh::EndpointId;

use crate::{Caller, Host, lock};

impl Host {
    pub(crate) fn pair(self: &Arc<Self>, link: &str) -> anyhow::Result<()> {
        let device = Remote::parse(link).context("not a device link")?;
        if device.id == self.me.id {
            return Ok(());
        }

        let added = {
            let mut roster = lock(&self.roster);
            let added = roster.add(&device);
            if added {
                roster.save();
            }
            added
        };

        if added {
            let host = self.clone();
            tokio::spawn(async move {
                let roster = lock(&host.roster).all();
                match device.join(&roster).await {
                    Ok(theirs) => host.absorb(device.id, &theirs),
                    Err(error) => log::warn!("cannot pair with {}: {error:#}", device.name),
                }
                host.spread();
            });
        }

        Ok(())
    }

    pub(crate) fn join(self: &Arc<Self>, incoming: &[Member]) -> Vec<Member> {
        let roster = {
            let mut roster = lock(&self.roster);
            roster.adopt(incoming);
            roster.save();
            roster.all()
        };
        self.spread();

        roster
    }

    pub(crate) fn sync(
        self: &Arc<Self>,
        caller: Caller,
        incoming: &[Member],
    ) -> Option<Vec<Member>> {
        let from = self.caller_id(caller);
        if !lock(&self.roster).knows(from) {
            return None;
        }

        self.absorb(from, incoming);

        Some(lock(&self.roster).all())
    }

    pub(crate) fn absorb(self: &Arc<Self>, from: EndpointId, incoming: &[Member]) {
        let changed = {
            let mut roster = lock(&self.roster);
            let trusted = roster.trusted(from);
            let changed = roster.merge(incoming, trusted);
            if changed {
                roster.save();
            }
            changed
        };

        if changed {
            self.spread();
        }
    }

    pub(crate) fn trust(self: &Arc<Self>, caller: Caller, id: EndpointId) -> String {
        let changed = {
            let mut roster = lock(&self.roster);
            if !roster.trusted(self.caller_id(caller)) {
                return DENIED.to_owned();
            }
            let changed = roster.trust(id);
            if changed {
                roster.save();
            }
            changed
        };

        if changed {
            self.spread();
        }

        "ok".to_owned()
    }

    pub(crate) fn unpair(self: &Arc<Self>, caller: Caller, id: EndpointId) -> String {
        let removed = {
            let mut roster = lock(&self.roster);
            if id == self.me.id || !roster.trusted(self.caller_id(caller)) {
                return DENIED.to_owned();
            }
            let removed = roster.unpair(id);
            roster.save();
            removed
        };

        if let Some(device) = removed {
            self.send(device);
            self.spread();
        }

        "ok".to_owned()
    }

    pub(crate) fn rename(self: &Arc<Self>, id: EndpointId, name: &str) {
        let changed = {
            let mut roster = lock(&self.roster);
            let changed = roster.rename(id, name);
            if changed {
                roster.save();
            }
            changed
        };

        if changed {
            self.spread();
        }
    }

    pub(crate) fn spread(self: &Arc<Self>) {
        let peers = lock(&self.roster).others();

        for device in peers {
            self.send(device);
        }
    }

    pub(crate) fn send(self: &Arc<Self>, device: Remote) {
        let host = self.clone();
        tokio::spawn(async move {
            let roster = lock(&host.roster).all();
            match device.sync(&roster).await {
                Ok(theirs) => host.absorb(device.id, &theirs),
                Err(error) => log::debug!("cannot sync with {}: {error:#}", device.name),
            }
        });
    }
}
