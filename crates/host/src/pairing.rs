use std::sync::Arc;
use std::time::Instant;

use atrix_client::{DENIED, INVITE_LIFETIME, Member, Remote};
use iroh::EndpointId;

use crate::{Caller, Host, lock};

impl Host {
    pub(crate) async fn pair(self: &Arc<Self>, link: &str) -> anyhow::Result<()> {
        let device = Remote::resolve(link).await?;
        if device.id == self.me.id {
            return Ok(());
        }

        let offer = {
            let mut offer = lock(&self.roster).clone();
            offer.add(&device);
            offer.all()
        };
        let theirs = device.join(&offer).await?;
        {
            let mut roster = lock(&self.roster);
            roster.add(&device);
            roster.save();
        }
        self.absorb(device.id, &theirs);
        self.spread();

        Ok(())
    }

    pub(crate) fn join(
        self: &Arc<Self>,
        caller: Caller,
        incoming: &[Member],
    ) -> Option<Vec<Member>> {
        let from = self.caller_id(caller);
        let invited = (lock(&self.admitted).remove(&from))
            .is_some_and(|since| since.elapsed() < INVITE_LIFETIME);
        if !invited && !self.privileged(caller) {
            return None;
        }

        let roster = {
            let mut roster = lock(&self.roster);
            roster.adopt(from, incoming);
            roster.save();
            roster.all()
        };
        self.spread();

        Some(roster)
    }

    pub(crate) fn redeem(
        self: &Arc<Self>,
        caller: Caller,
        code: &str,
        guest: Option<&str>,
    ) -> String {
        let born = lock(&self.invites).remove(code);
        if born.is_none_or(|born| born.elapsed() >= INVITE_LIFETIME) {
            return DENIED.to_owned();
        }
        lock(&self.redeemed).insert(code.to_owned());

        if let Caller::Peer(id) = caller {
            match guest {
                Some(name) => {
                    {
                        let mut roster = lock(&self.roster);
                        roster.add(&Remote::guest(id, name));
                        roster.save();
                    }
                    self.spread();
                }
                None => {
                    let mut admitted = lock(&self.admitted);
                    admitted.retain(|_, since| since.elapsed() < INVITE_LIFETIME);
                    admitted.insert(id, Instant::now());
                }
            }
        }

        self.me().link()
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
            let changed = roster.merge(from, incoming, trusted);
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
            let from = self.caller_id(caller);
            if id == self.me.id || (from != id && !roster.trusted(from)) {
                return DENIED.to_owned();
            }
            let removed = roster.unpair(id);
            roster.save();
            removed
        };

        if let Some(member) = removed {
            if let Some(device) = member.remote() {
                self.send(device);
            }
            self.spread();
        }

        "ok".to_owned()
    }

    pub(crate) fn rename(self: &Arc<Self>, caller: Caller, id: EndpointId, name: &str) -> String {
        let changed = {
            let mut roster = lock(&self.roster);
            if matches!(caller, Caller::Peer(from) if from != id && !roster.trusted(from)) {
                return DENIED.to_owned();
            }
            let changed = roster.rename(id, name);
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
