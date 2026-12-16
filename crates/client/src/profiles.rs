use serde::{Deserialize, Serialize};

use crate::{Agent, Remote};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub harness: String,
    pub path: String,
    pub custom: bool,
    pub agent: Option<Agent>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Profiles {
    pub profiles: Vec<Profile>,
    pub isolated: Vec<String>,
}

pub fn split(harness: &str) -> (&str, Option<&str>) {
    match harness.split_once('@') {
        Some((harness, profile)) => (harness, Some(profile)),
        None => (harness, None),
    }
}

impl Remote {
    pub async fn profiles(&self) -> anyhow::Result<Profiles> {
        self.listed(&[]).await
    }

    pub async fn refresh_profiles(&self) -> anyhow::Result<Profiles> {
        self.listed(&[("fresh", "1")]).await
    }

    async fn listed(&self, params: &[(&str, &str)]) -> anyhow::Result<Profiles> {
        let answer = self.ask("profiles", params).await?;

        Ok(serde_json::from_str(self.answered(&answer)?)?)
    }

    pub async fn create_profile(
        &self,
        harness: &str,
        name: &str,
        path: Option<&str>,
    ) -> anyhow::Result<Profile> {
        let mut params = vec![("harness", harness), ("name", name)];
        if let Some(path) = path {
            params.push(("path", path));
        }
        let answer = self.ask("profile_create", &params).await?;

        Ok(serde_json::from_str(self.answered(&answer)?)?)
    }

    pub async fn install_profile(&self, name: &str) -> anyhow::Result<Profile> {
        let answer = self.ask("profile_install", &[("name", name)]).await?;

        Ok(serde_json::from_str(self.answered(&answer)?)?)
    }

    pub async fn remove_profile(&self, name: &str) -> anyhow::Result<()> {
        let answer = self.ask("profile_remove", &[("name", name)]).await?;
        self.answered(&answer)?;

        Ok(())
    }
}
