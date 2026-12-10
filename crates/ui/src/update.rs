#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod desktop {
    use std::process::Command;

    use self_update::backends::github::Update;

    fn updater() -> anyhow::Result<Update> {
        Ok(Update::configure()
            .repo_owner("pleahmacaka")
            .repo_name("atrix")
            .bin_name("atrix")
            .current_version(env!("CARGO_PKG_VERSION"))
            .no_confirm(true)
            .show_download_progress(false)
            .show_output(false)
            .build()?)
    }

    pub fn latest() -> anyhow::Result<Option<String>> {
        let newer = updater()?.get_newer_releases()?;

        Ok(newer
            .all()
            .first()
            .map(|release| release.version().to_owned()))
    }

    pub fn install() -> anyhow::Result<()> {
        updater()?.update()?;
        Command::new(std::env::current_exe()?).spawn()?;
        std::process::exit(0);
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub use desktop::{install, latest};

#[cfg(any(target_os = "android", target_os = "ios"))]
pub fn latest() -> anyhow::Result<Option<String>> {
    Ok(None)
}

#[cfg(any(target_os = "android", target_os = "ios"))]
pub fn install() -> anyhow::Result<()> {
    anyhow::bail!("updates come from the app store")
}
