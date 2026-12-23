use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::path::Path;

use anyhow::Context;
use iroh::SecretKey;

use crate::now;

pub fn persist(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let temp = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let mut file = File::create(&temp)?;
    guard(&temp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);

    fs::rename(&temp, path).inspect_err(|_| {
        let _ = fs::remove_file(&temp);
    })
}

#[cfg(unix)]
pub fn guard(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
pub fn guard(_: &Path) -> io::Result<()> {
    Ok(())
}

pub fn stored<T>(path: &Path, parse: impl FnOnce(&[u8]) -> Option<T>) -> anyhow::Result<Option<T>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(error).with_context(|| format!("cannot read {}", path.display()));
        }
    };
    let parsed = parse(&bytes);
    if parsed.is_none() {
        let kept = path.with_extension(format!("{}.damaged", now()));
        fs::rename(path, &kept)
            .with_context(|| format!("cannot keep the damaged {}", path.display()))?;
        log::error!("{} is damaged, kept as {}", path.display(), kept.display());
    }

    Ok(parsed)
}

pub fn secret(dir: &Path) -> anyhow::Result<SecretKey> {
    let path = dir.join("key");

    if let Some(bytes) = stored(&path, |bytes| <[u8; 32]>::try_from(bytes).ok())? {
        if let Err(error) = guard(&path) {
            log::warn!("cannot hide the device key from other users: {error}");
        }

        return Ok(SecretKey::from_bytes(&bytes));
    }

    let key = SecretKey::generate();
    persist(&path, &key.to_bytes())?;

    Ok(key)
}
