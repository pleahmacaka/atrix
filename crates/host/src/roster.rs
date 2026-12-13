use std::path::{Path, PathBuf};

use atrix_client::{Member, Remote, now};
use iroh::{EndpointId, SecretKey};

pub struct Roster {
    me: EndpointId,
    members: Vec<Member>,
    path: PathBuf,
}

impl Roster {
    pub fn load(dir: &Path, me: &Remote) -> Self {
        let path = dir.join("roster.json");
        let stored: Option<Vec<Member>> = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok());

        let mut roster = Self {
            me: me.id,
            members: stored.unwrap_or_else(|| legacy(dir)),
            path,
        };
        if roster.find(me.id).is_none() {
            roster.members.push(Member {
                link: me.link(),
                name: me.name.clone(),
                named: 0,
                added: now(),
                trusted: true,
                removed: None,
            });
        }
        roster.save();

        roster
    }

    pub fn save(&self) {
        let written = serde_json::to_string_pretty(&self.members)
            .map_err(std::io::Error::other)
            .and_then(|text| std::fs::write(&self.path, text));
        if let Err(error) = written {
            log::warn!("cannot save the device list: {error}");
        }
    }

    pub fn all(&self) -> Vec<Member> {
        self.members.clone()
    }

    pub fn present(&self) -> Vec<Member> {
        self.members
            .iter()
            .filter(|member| member.present())
            .cloned()
            .collect()
    }

    pub fn others(&self) -> Vec<Remote> {
        self.members
            .iter()
            .filter(|member| member.present() && member.id() != Some(self.me))
            .filter_map(Member::remote)
            .collect()
    }

    pub fn name(&self) -> Option<String> {
        self.find(self.me).map(|member| member.name.clone())
    }

    pub fn knows(&self, id: EndpointId) -> bool {
        self.find(id).is_some_and(Member::present)
    }

    pub fn trusted(&self, id: EndpointId) -> bool {
        self.find(id)
            .is_some_and(|member| member.present() && member.is_trusted(now()))
    }

    pub fn add(&mut self, device: &Remote) -> bool {
        let added = Member {
            link: device.link(),
            name: device.name.clone(),
            named: 0,
            added: now(),
            trusted: false,
            removed: None,
        };

        match self.find_mut(device.id) {
            Some(member) if member.present() => false,
            Some(member) => {
                member.added = added.added;
                member.trusted = false;
                true
            }
            None => {
                self.members.push(added);
                true
            }
        }
    }

    pub fn trust(&mut self, id: EndpointId) -> bool {
        match self.find_mut(id) {
            Some(member) if member.present() && !member.trusted => {
                member.trusted = true;
                true
            }
            _ => false,
        }
    }

    pub fn unpair(&mut self, id: EndpointId) -> Option<Remote> {
        let member = self.find_mut(id).filter(|member| member.present())?;
        member.removed = Some(now().max(member.added + 1));

        member.remote()
    }

    pub fn rename(&mut self, id: EndpointId, name: &str) -> bool {
        let Some(member) = self.find_mut(id) else {
            return false;
        };

        member.name = name.to_owned();
        member.named = now().max(member.named + 1);

        true
    }

    pub fn adopt(&mut self, incoming: &[Member]) {
        let me = self.me;
        let mine = incoming.iter().find(|member| member.id() == Some(me));

        if let (Some(mine), Some(member)) = (mine, self.find_mut(me)) {
            member.added = mine.added;
            member.trusted = mine.trusted;
            member.removed = None;
        }
        self.merge(incoming, true);
    }

    pub fn merge(&mut self, incoming: &[Member], from_trusted: bool) -> bool {
        let mut changed = false;

        for theirs in incoming {
            let Some(id) = theirs.id() else {
                continue;
            };
            let Some(ours) = self.find_mut(id) else {
                if theirs.present() || from_trusted {
                    let mut member = theirs.clone();
                    member.trusted &= from_trusted;
                    self.members.push(member);
                    changed = true;
                }
                continue;
            };

            if theirs.named > ours.named {
                ours.name.clone_from(&theirs.name);
                ours.named = theirs.named;
                changed = true;
            }
            if from_trusted && theirs.added > ours.added && theirs.present() {
                ours.added = theirs.added;
                changed = true;
            }
            if from_trusted && theirs.trusted && !ours.trusted {
                ours.trusted = true;
                changed = true;
            }
            if from_trusted && theirs.removed > ours.removed {
                ours.removed = theirs.removed;
                changed = true;
            }
        }

        if !self.find(self.me).is_some_and(Member::present) {
            self.leave();
            changed = true;
        }

        changed
    }

    fn leave(&mut self) {
        let me = self.me;
        self.members.retain(|member| member.id() == Some(me));
        if let Some(member) = self.members.first_mut() {
            member.added = now();
            member.trusted = true;
            member.removed = None;
        }
    }

    fn find(&self, id: EndpointId) -> Option<&Member> {
        self.members.iter().find(|member| member.id() == Some(id))
    }

    fn find_mut(&mut self, id: EndpointId) -> Option<&mut Member> {
        self.members
            .iter_mut()
            .find(|member| member.id() == Some(id))
    }
}

fn legacy(dir: &Path) -> Vec<Member> {
    let links: Vec<String> = std::fs::read_to_string(dir.join("devices.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();

    links
        .iter()
        .filter_map(|link| Remote::parse(link))
        .map(|device| Member {
            link: device.link(),
            name: device.name,
            named: 0,
            added: now(),
            trusted: true,
            removed: None,
        })
        .collect()
}

pub fn secret(dir: &Path) -> anyhow::Result<SecretKey> {
    let path = dir.join("key");

    if let Ok(bytes) = std::fs::read(&path)
        && let Ok(bytes) = <[u8; 32]>::try_from(bytes.as_slice())
    {
        return Ok(SecretKey::from_bytes(&bytes));
    }

    let key = SecretKey::generate();
    std::fs::create_dir_all(dir)?;
    std::fs::write(&path, key.to_bytes())?;

    Ok(key)
}
