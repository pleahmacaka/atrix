#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod desktop {
    use self_update::backends::github::Update;

    fn updater() -> anyhow::Result<Update> {
        Ok(Update::configure()
            .repo_owner("pleahmacaka")
            .repo_name("atrix")
            .bin_name("atrix")
            .asset_identifier(if cfg!(windows) { "portable" } else { ".tar.gz" })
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

    pub fn download() -> anyhow::Result<String> {
        Ok(updater()?.update()?.version().to_owned())
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub use desktop::{download, latest};

#[cfg(any(target_os = "android", target_os = "ios"))]
pub fn latest() -> anyhow::Result<Option<String>> {
    Ok(None)
}

#[cfg(any(target_os = "android", target_os = "ios"))]
pub fn download() -> anyhow::Result<String> {
    anyhow::bail!("updates come from the app store")
}
