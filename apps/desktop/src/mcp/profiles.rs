use rmcp::handler::server::wrapper::Parameters;
use rmcp::schemars::{self, JsonSchema};
use rmcp::{tool, tool_router};
use serde::Deserialize;

use super::{Atrix, DEVICE, DeviceArgs, fail, json};

#[derive(Deserialize, JsonSchema)]
struct CreateArgs {
    #[schemars(description = DEVICE)]
    device: Option<String>,
    #[schemars(description = "Harness id from list_profiles' `isolated`, like codex.")]
    harness: String,
    #[schemars(
        description = "Profile name: lowercase letters, digits and dashes, unique per device."
    )]
    name: String,
    #[schemars(
        description = "Absolute folder to install into. Defaults to the device's Atrix data folder."
    )]
    path: Option<String>,
    #[schemars(description = "Install the harness into the profile right away.")]
    install: Option<bool>,
}

#[derive(Deserialize, JsonSchema)]
struct NameArgs {
    #[schemars(description = DEVICE)]
    device: Option<String>,
    #[schemars(description = "Profile name from list_profiles.")]
    name: String,
}

#[derive(Deserialize, JsonSchema)]
struct ConfigureArgs {
    #[schemars(description = DEVICE)]
    device: Option<String>,
    #[schemars(description = "Profile id from list_profiles, like codex@work.")]
    profile: String,
    #[schemars(
        description = "Config file name or path from a previous configure_profile call. Omit to list the files."
    )]
    file: Option<String>,
    #[schemars(description = "New full file content. Omit to read the file.")]
    content: Option<String>,
}

#[tool_router(router = profile_router, vis = "pub(super)")]
impl Atrix {
    #[tool(
        description = "List harness profiles on a device: isolated installs with their own settings and login. Each has an id like codex@work to pass to new_session. `isolated` lists harnesses that can have profiles."
    )]
    async fn list_profiles(
        &self,
        Parameters(args): Parameters<DeviceArgs>,
    ) -> Result<String, String> {
        let remote = self.device(args.device.as_deref()).await?;
        let listed = remote
            .profiles()
            .await
            .map_err(fail("check the device with list_devices"))?;

        json(&listed)
    }

    #[tool(
        description = "Create a harness profile on a device, optionally installing the harness into it. Needs a trusted device."
    )]
    async fn create_profile(
        &self,
        Parameters(args): Parameters<CreateArgs>,
    ) -> Result<String, String> {
        let remote = self.device(args.device.as_deref()).await?;
        let created = remote
            .create_profile(&args.harness, &args.name, args.path.as_deref())
            .await
            .map_err(fail("check the harness with list_profiles"))?;
        if !args.install.unwrap_or(false) {
            return json(&created);
        }
        let installed = remote
            .install_profile(&created.name)
            .await
            .map_err(fail("retry with install_profile"))?;

        json(&installed)
    }

    #[tool(
        description = "Install the harness into a profile. Takes a minute or more. Needs a trusted device."
    )]
    async fn install_profile(
        &self,
        Parameters(args): Parameters<NameArgs>,
    ) -> Result<String, String> {
        let remote = self.device(args.device.as_deref()).await?;
        let installed = remote
            .install_profile(&args.name)
            .await
            .map_err(fail("check the profile with list_profiles"))?;

        json(&installed)
    }

    #[tool(
        description = "Update a profile's harness to its latest version. Needs a trusted device."
    )]
    async fn update_profile(
        &self,
        Parameters(args): Parameters<NameArgs>,
    ) -> Result<String, String> {
        self.install_profile(Parameters(args)).await
    }

    #[tool(
        description = "Remove a profile with its install, settings and login. Needs a trusted device."
    )]
    async fn remove_profile(
        &self,
        Parameters(args): Parameters<NameArgs>,
    ) -> Result<String, String> {
        let remote = self.device(args.device.as_deref()).await?;
        remote
            .remove_profile(&args.name)
            .await
            .map_err(fail("check the profile with list_profiles"))?;

        Ok("removed".to_owned())
    }

    #[tool(
        description = "Read or write a profile's own config files. Without file, lists them. With file, returns its content. With file and content, replaces it after checking the syntax, keeping a backup of the first version."
    )]
    async fn configure_profile(
        &self,
        Parameters(args): Parameters<ConfigureArgs>,
    ) -> Result<String, String> {
        let remote = self.device(args.device.as_deref()).await?;
        let files = remote
            .configs(&args.profile)
            .await
            .map_err(fail("check the profile id with list_profiles"))?;
        let Some(wanted) = args.file else {
            return json(&files);
        };
        let file = files
            .iter()
            .find(|file| file.path.ends_with(&wanted))
            .ok_or_else(|| {
                format!(
                    "{wanted} is not a config file of {}; list them by omitting file.",
                    args.profile
                )
            })?;
        let Some(content) = args.content else {
            return json(file);
        };
        remote
            .save_config(&args.profile, &file.path, file.content.as_deref(), &content)
            .await
            .map_err(fail("fix the content and call configure_profile again"))?;

        Ok("saved".to_owned())
    }
}
