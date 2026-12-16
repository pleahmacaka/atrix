use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use atrix_client::bot::{self, Channel};

const SLUG_LIMIT: usize = 200;

pub(super) fn all(dir: &Path, me: &str, channels: &[Channel]) {
    if !bot::legacy_folders(dir).is_dir() {
        return;
    }
    let live = crate::live::live_sessions();

    for channel in channels {
        if let Err(error) = one(dir, me, channel, |session| live.contains(session)) {
            log::warn!("channel {} keeps its old folder: {error:#}", channel.id);
        }
    }
}

pub(super) fn one(
    dir: &Path,
    me: &str,
    channel: &Channel,
    busy: impl Fn(&str) -> bool,
) -> anyhow::Result<()> {
    let old = bot::legacy_folders(dir).join(&channel.id);
    let new = bot::folders(dir).join(&channel.id);
    if !old.is_dir() || new.exists() {
        return Ok(());
    }
    let session = channel.session.as_deref().filter(|_| channel.owner == me);
    if session.is_some_and(&busy) {
        return Ok(());
    }
    let projects = match session {
        Some(_) => transcripts(&channel.harness)?,
        None => None,
    };

    if let Some(parent) = new.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::rename(&old, &new).context("cannot move the channel folder")?;

    if let (Some(projects), Some(session)) = (projects, session)
        && let Err(error) = relocate(&projects, session, &old, &new)
    {
        std::fs::rename(&new, &old).context("cannot put the channel folder back")?;
        return Err(error);
    }

    Ok(())
}

fn transcripts(harness: &str) -> anyhow::Result<Option<PathBuf>> {
    let detected = crate::profiles::detect(harness)?;

    match detected.install.harness.id {
        "claude-code" => {
            let state = detected
                .state_dir
                .context("cannot find where Claude Code keeps its sessions")?;
            Ok(Some(state.join("projects")))
        }
        "codex" => Ok(None),
        other => anyhow::bail!("{other} cannot resume a session from another folder"),
    }
}

fn relocate(projects: &Path, session: &str, old: &Path, new: &Path) -> anyhow::Result<()> {
    let name = format!("{session}.jsonl");
    let Some(from) = find(projects, &slug(old), &name) else {
        return Ok(());
    };
    let target = projects.join(slug(new));
    anyhow::ensure!(
        !target.join(&name).exists(),
        "the session {session} already exists in the new folder"
    );
    std::fs::create_dir_all(&target)?;

    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut shift = |part: &str| -> anyhow::Result<()> {
        let (src, dst) = (from.join(part), target.join(part));
        std::fs::rename(&src, &dst)?;
        moved.push((src, dst));

        Ok(())
    };
    let mut done = shift(&name);
    if done.is_ok() && from.join(session).is_dir() && !target.join(session).exists() {
        done = shift(session);
    }
    if done.is_ok() {
        done = stamp(&target.join(&name), session, new);
    }

    if done.is_err() {
        for (src, dst) in moved.iter().rev() {
            let _ = std::fs::rename(dst, src);
        }
    }

    done
}

fn find(projects: &Path, expected: &str, name: &str) -> Option<PathBuf> {
    let expected = projects.join(expected);
    if expected.join(name).is_file() {
        return Some(expected);
    }

    std::fs::read_dir(projects)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .find(|dir| dir.join(name).is_file())
}

fn stamp(path: &Path, session: &str, cwd: &Path) -> anyhow::Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .append(true)
        .open(path)?;
    let mut line = String::new();
    if file.seek(SeekFrom::End(-1)).is_ok() {
        let mut last = [0u8; 1];
        file.read_exact(&mut last)?;
        if last[0] != b'\n' {
            line.push('\n');
        }
    }
    let record = serde_json::json!({
        "type": "relocated",
        "sessionId": session,
        "relocatedCwd": cwd.to_string_lossy(),
    });
    line.push_str(&serde_json::to_string(&record)?);
    line.push('\n');

    file.write_all(line.as_bytes())?;

    Ok(())
}

fn slug(path: &Path) -> String {
    let text = path.to_string_lossy();
    let units: Vec<u16> = text.encode_utf16().collect();
    let clean: String = units
        .iter()
        .map(|&unit| match char::from_u32(u32::from(unit)) {
            Some(c) if c.is_ascii_alphanumeric() => c,
            _ => '-',
        })
        .collect();
    if clean.len() <= SLUG_LIMIT {
        return clean;
    }

    let hash = units.iter().fold(0i32, |hash, &unit| {
        hash.wrapping_shl(5)
            .wrapping_sub(hash)
            .wrapping_add(i32::from(unit))
    });

    format!(
        "{}-{}",
        &clean[..SLUG_LIMIT],
        base36(i64::from(hash).unsigned_abs())
    )
}

fn base36(mut value: u64) -> String {
    let mut digits = Vec::new();
    loop {
        let digit = u32::try_from(value % 36).unwrap_or(0);
        digits.push(char::from_digit(digit, 36).unwrap_or('0'));
        value /= 36;
        if value == 0 {
            break;
        }
    }

    digits.iter().rev().collect()
}
