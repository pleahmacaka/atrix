use russh_sftp::client::fs::Metadata;
use russh_sftp::protocol::FileAttributes;
use tokio::io::AsyncWriteExt;
use tokio::sync::Mutex;

use crate::Session;
use crate::args;
use crate::link::Link;

const READ_MAX: u64 = 10 << 20;

const LINES: usize = 2000;

const LINE_MAX: usize = 2000;

const LIST_MAX: usize = 1000;

pub async fn resolve(link: &Link, path: &str) -> Result<String, String> {
    let path = lexical(link, path)?;
    linked(link, &path).await?;

    Ok(path)
}

async fn examine(link: &Link, path: &str) -> Result<(String, Option<Metadata>), String> {
    let path = lexical(link, path)?;
    let (linked, meta) = tokio::join!(linked(link, &path), metadata(link, &path));
    linked?;

    Ok((path, meta))
}

fn lexical(link: &Link, path: &str) -> Result<String, String> {
    let joined = if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("{}/{path}", link.root)
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in joined.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    let path = format!("/{}", parts.join("/"));
    if !inside(&link.root, &path) {
        return Err(format!(
            "{path} is outside the project root {}; use a path inside it.",
            link.root
        ));
    }

    Ok(path)
}

async fn linked(link: &Link, path: &str) -> Result<(), String> {
    let mut probe = path;
    loop {
        if let Ok(real) = link.sftp.canonicalize(probe).await {
            let real = real.to_string();
            if !inside(&link.root, &real) {
                return Err(format!(
                    "{path} leads outside the project root {} through a link.",
                    link.root
                ));
            }
            break;
        }
        match probe.rsplit_once('/') {
            Some((parent, _)) if !parent.is_empty() => probe = parent,
            _ => break,
        }
    }

    Ok(())
}

pub fn inside(root: &str, path: &str) -> bool {
    let root = root.trim_end_matches('/');

    path == root || root.is_empty() || path.starts_with(&format!("{root}/"))
}

async fn metadata(link: &Link, path: &str) -> Option<Metadata> {
    link.sftp.metadata(path).await.ok()
}

fn guard(session: &Session, path: &str, meta: &Metadata) -> Result<(), String> {
    match session.read.get(path) {
        None => Err(format!(
            "{path} has not been read yet; Read it before changing it."
        )),
        Some(seen) if *seen != meta.mtime => Err(format!(
            "{path} changed since it was read; Read it again before changing it."
        )),
        Some(_) => Ok(()),
    }
}

pub async fn read(
    link: &Link,
    session: &Mutex<Session>,
    args: args::Read,
) -> Result<String, String> {
    let (path, meta) = examine(link, &args.file_path).await?;
    let meta = meta.ok_or_else(|| format!("{path} does not exist."))?;
    if meta.is_dir() {
        return Err(format!("{path} is a folder; list it with LS."));
    }
    if meta.len() > READ_MAX {
        return Err(format!(
            "{path} is {} bytes, more than {READ_MAX}; read parts of it with Bash, like sed -n.",
            meta.len()
        ));
    }

    let bytes = link
        .sftp
        .read(path.as_str())
        .await
        .map_err(|error| format!("Cannot read {path}: {error}."))?;
    (session.lock().await.read).insert(path.clone(), meta.mtime);

    if bytes.iter().take(8000).any(|byte| *byte == 0) {
        return Ok(format!("{path} is a binary file of {} bytes.", bytes.len()));
    }
    let text = String::from_utf8_lossy(&bytes);
    if text.is_empty() {
        return Ok(format!("{path} exists and is empty."));
    }

    let start = args.offset.unwrap_or(1).max(1);
    let limit = args.limit.unwrap_or(LINES).max(1);
    let shown: Vec<String> = text
        .lines()
        .enumerate()
        .skip(start - 1)
        .take(limit)
        .map(|(index, line)| {
            let line: String = line.chars().take(LINE_MAX).collect();
            format!("{:>6}\t{line}", index + 1)
        })
        .collect();
    if shown.is_empty() {
        return Ok(format!(
            "{path} has {} lines; offset {start} is past the end.",
            text.lines().count()
        ));
    }

    Ok(shown.join("\n"))
}

pub async fn write(
    link: &Link,
    session: &mut Session,
    args: args::Write,
) -> Result<String, String> {
    let (path, existing) = examine(link, &args.file_path).await?;
    if let Some(meta) = &existing {
        if meta.is_dir() {
            return Err(format!("{path} is a folder."));
        }
        guard(session, &path, meta)?;
    }

    parents(link, &path).await?;
    save(link, &path, args.content.as_bytes(), existing.as_ref()).await?;
    let saved = metadata(link, &path).await.and_then(|meta| meta.mtime);
    session.read.insert(path.clone(), saved);

    let verb = if existing.is_some() {
        "Updated"
    } else {
        "Created"
    };

    Ok(format!(
        "{verb} {path} ({} lines).",
        args.content.lines().count()
    ))
}

pub async fn edit(link: &Link, session: &mut Session, args: args::Edit) -> Result<String, String> {
    let (path, meta) = examine(link, &args.file_path).await?;
    let meta = meta.ok_or_else(|| format!("{path} does not exist; create it with Write."))?;
    guard(session, &path, &meta)?;
    if args.old_string.is_empty() {
        return Err("old_string is empty; pass the exact text to replace.".to_owned());
    }
    if args.old_string == args.new_string {
        return Err("old_string and new_string are the same; nothing would change.".to_owned());
    }

    let bytes = link
        .sftp
        .read(path.as_str())
        .await
        .map_err(|error| format!("Cannot read {path}: {error}."))?;
    let text = String::from_utf8(bytes).map_err(|_| format!("{path} is not UTF-8 text."))?;
    let count = text.matches(&args.old_string).count();
    match count {
        0 => {
            return Err(format!(
                "old_string was not found in {path}; Read the file and copy the text exactly."
            ));
        }
        1 => {}
        _ if args.replace_all => {}
        _ => {
            return Err(format!(
                "old_string appears {count} times in {path}; add surrounding lines to make it unique, or set replace_all."
            ));
        }
    }

    let changed = if args.replace_all {
        text.replace(&args.old_string, &args.new_string)
    } else {
        text.replacen(&args.old_string, &args.new_string, 1)
    };
    save(link, &path, changed.as_bytes(), Some(&meta)).await?;
    let saved = metadata(link, &path).await.and_then(|meta| meta.mtime);
    session.read.insert(path.clone(), saved);
    let replaced = if args.replace_all { count } else { 1 };

    Ok(format!("Edited {path}: {replaced} replacement(s)."))
}

pub async fn list(link: &Link, args: args::List) -> Result<String, String> {
    let path = resolve(link, &args.path).await?;
    let mut ignore = globset::GlobSetBuilder::new();
    for pattern in &args.ignore {
        let glob = globset::Glob::new(pattern)
            .map_err(|error| format!("{pattern} is not a valid glob: {error}."))?;
        ignore.add(glob);
    }
    let ignore = ignore
        .build()
        .map_err(|error| format!("Invalid ignore patterns: {error}."))?;

    let entries = link
        .sftp
        .read_dir(path.as_str())
        .await
        .map_err(|error| format!("Cannot list {path}: {error}."))?;
    let mut names: Vec<String> = entries
        .map(|entry| {
            let name = entry.file_name().to_string();
            if entry.file_type().is_dir() {
                format!("{name}/")
            } else {
                name
            }
        })
        .filter(|name| !ignore.is_match(name.trim_end_matches('/')))
        .collect();
    names.sort();
    let total = names.len();
    names.truncate(LIST_MAX);

    let mut text = format!("{path}/\n");
    for name in &names {
        text.push_str(&format!("  {name}\n"));
    }
    if total > LIST_MAX {
        text.push_str(&format!("  ... {} more\n", total - LIST_MAX));
    }

    Ok(text)
}

async fn parents(link: &Link, path: &str) -> Result<(), String> {
    let Some((parent, _)) = path.rsplit_once('/') else {
        return Ok(());
    };
    if parent.is_empty() || metadata(link, parent).await.is_some() {
        return Ok(());
    }

    let mut missing = Vec::new();
    let mut probe = parent;
    while metadata(link, probe).await.is_none() {
        missing.push(probe);
        match probe.rsplit_once('/') {
            Some((up, _)) if !up.is_empty() => probe = up,
            _ => break,
        }
    }
    for dir in missing.into_iter().rev() {
        link.sftp
            .create_dir(dir)
            .await
            .map_err(|error| format!("Cannot create the folder {dir}: {error}."))?;
    }

    Ok(())
}

pub(crate) async fn save(
    link: &Link,
    path: &str,
    bytes: &[u8],
    existing: Option<&Metadata>,
) -> Result<(), String> {
    let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
    let temp = format!("{dir}/.{name}.atrix-{}", uuid::Uuid::new_v4().simple());

    let written = async {
        let mut file = link.sftp.create(temp.as_str()).await?;
        file.write_all(bytes).await?;
        file.close().await?;
        if let Some(mode) = existing.and_then(|meta| meta.permissions) {
            let attributes = FileAttributes {
                permissions: Some(mode & 0o7777),
                ..FileAttributes::empty()
            };
            link.sftp.set_metadata(temp.as_str(), attributes).await?;
        }
        if !link.sftp.posix_rename(temp.as_str(), path).await? {
            let _ = link.sftp.remove_file(path).await;
            link.sftp.rename(temp.as_str(), path).await?;
        }

        Ok::<(), anyhow::Error>(())
    }
    .await;

    if let Err(error) = written {
        let _ = link.sftp.remove_file(temp.as_str()).await;
        return Err(format!("Cannot write {path}: {error:#}."));
    }

    Ok(())
}
