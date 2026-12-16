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
mod mobile {
    use std::fs::{self, File};
    use std::path::{Path, PathBuf};
    use std::sync::OnceLock;

    use anyhow::Context;
    use serde::Deserialize;

    const RELEASE: &str = "https://api.github.com/repos/pleahmacaka/atrix/releases/latest";

    const APK: &str = "-android-arm64.apk";

    pub struct Installer {
        pub folder: fn() -> Result<PathBuf, String>,
        pub install: fn(&Path) -> Result<(), String>,
    }

    pub static INSTALLER: OnceLock<Installer> = OnceLock::new();

    #[derive(Deserialize)]
    struct Release {
        tag_name: String,
        assets: Vec<Asset>,
    }

    #[derive(Deserialize)]
    struct Asset {
        name: String,
        browser_download_url: String,
    }

    fn parts(version: &str) -> Vec<u64> {
        version
            .split('.')
            .map(|part| part.parse().unwrap_or_default())
            .collect()
    }

    fn release() -> anyhow::Result<Option<(String, String)>> {
        let body = ureq::get(RELEASE)
            .header("User-Agent", "atrix")
            .call()?
            .body_mut()
            .read_to_string()?;
        let release: Release = serde_json::from_str(&body)?;
        if parts(&release.tag_name) <= parts(env!("CARGO_PKG_VERSION")) {
            return Ok(None);
        }

        Ok(release
            .assets
            .into_iter()
            .find(|asset| asset.name.ends_with(APK))
            .map(|asset| (release.tag_name, asset.browser_download_url)))
    }

    pub fn latest() -> anyhow::Result<Option<String>> {
        if INSTALLER.get().is_none() {
            return Ok(None);
        }

        Ok(release()?.map(|(version, _)| version))
    }

    pub fn download() -> anyhow::Result<String> {
        let installer = INSTALLER.get().context("updates come from the app store")?;
        let (version, url) = release()?.context("no newer release")?;
        let folder = (installer.folder)().map_err(anyhow::Error::msg)?;
        fs::create_dir_all(&folder)?;
        let path = folder.join(format!("atrix-{version}.apk"));

        let mut response = ureq::get(&url).call()?;
        let mut file = File::create(&path)?;
        std::io::copy(&mut response.body_mut().as_reader(), &mut file)?;
        drop(file);
        (installer.install)(&path).map_err(anyhow::Error::msg)?;

        Ok(version)
    }
}

#[cfg(any(target_os = "android", target_os = "ios"))]
pub use mobile::{INSTALLER, Installer, download, latest};
