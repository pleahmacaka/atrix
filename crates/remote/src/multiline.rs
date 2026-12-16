use std::collections::BTreeSet;

use futures_util::future::join_all;
use regex::{Regex, RegexBuilder};

use crate::link::Link;
use crate::{args, quote};

const FILES_MAX: usize = 5000;

const FILE_MAX: u64 = 1 << 20;

const PARALLEL: usize = 16;

pub async fn grep(
    link: &Link,
    args: &args::Grep,
    path: &str,
    mode: &str,
) -> Result<Vec<String>, String> {
    let regex = RegexBuilder::new(&args.pattern)
        .case_insensitive(args.insensitive)
        .multi_line(true)
        .dot_matches_new_line(true)
        .build()
        .map_err(|error| {
            format!(
                "{} is not a valid regular expression: {error}.",
                args.pattern
            )
        })?;
    let filter = filter(args)?;
    let regex = &regex;

    let script = format!(
        "find {} -name .git -prune -o -type f -size -{FILE_MAX}c -print 2>/dev/null | head -n {FILES_MAX}",
        quote(path)
    );
    let output = link
        .run(&script, std::time::Duration::from_secs(60))
        .await
        .map_err(|error| format!("The remote search could not run: {error:#}."))?;
    let listed = String::from_utf8_lossy(&output.stdout).into_owned();
    let prefix = format!("{}/", path.trim_end_matches('/'));
    let files: Vec<&str> = listed
        .lines()
        .filter(|file| {
            let name = file.rsplit('/').next().unwrap_or(file);
            let relative = file.strip_prefix(&prefix).unwrap_or(file);
            filter
                .as_ref()
                .is_none_or(|set| set.is_match(name) || set.is_match(relative))
        })
        .collect();

    let mut found = Vec::new();
    for chunk in files.chunks(PARALLEL) {
        let read = join_all(chunk.iter().map(|file| link.sftp.read(*file))).await;
        for (file, bytes) in chunk.iter().zip(read) {
            if let Ok(bytes) = bytes {
                found.extend(matches(file, &bytes, regex, args, mode));
            }
        }
    }

    Ok(found)
}

fn filter(args: &args::Grep) -> Result<Option<globset::GlobSet>, String> {
    let patterns: Vec<String> = args
        .glob
        .iter()
        .cloned()
        .chain(args.kind.iter().map(|kind| format!("*.{kind}")))
        .collect();
    if patterns.is_empty() {
        return Ok(None);
    }

    let mut set = globset::GlobSetBuilder::new();
    for pattern in &patterns {
        let glob = globset::Glob::new(pattern)
            .map_err(|error| format!("{pattern} is not a valid glob: {error}."))?;
        set.add(glob);
    }

    set.build()
        .map(Some)
        .map_err(|error| format!("Invalid glob: {error}."))
}

fn matches(file: &str, bytes: &[u8], regex: &Regex, args: &args::Grep, mode: &str) -> Vec<String> {
    if bytes.iter().take(8000).any(|byte| *byte == 0) {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(bytes);

    match mode {
        "files_with_matches" if regex.is_match(&text) => vec![file.to_owned()],
        "count" => match regex.find_iter(&text).count() {
            0 => Vec::new(),
            count => vec![format!("{file}:{count}")],
        },
        "content" => content(file, &text, regex, args),
        _ => Vec::new(),
    }
}

fn content(file: &str, text: &str, regex: &Regex, args: &args::Grep) -> Vec<String> {
    let starts: Vec<usize> = std::iter::once(0)
        .chain(text.match_indices('\n').map(|(at, _)| at + 1))
        .collect();
    let line_of = |offset: usize| starts.partition_point(|start| *start <= offset) - 1;
    let before = args.before.or(args.context).unwrap_or(0);
    let after = args.after.or(args.context).unwrap_or(0);
    let last = text.lines().count().saturating_sub(1);

    let mut shown = BTreeSet::new();
    for found in regex.find_iter(text) {
        let first = line_of(found.start());
        let end = line_of(found.end().saturating_sub(1).max(found.start()));
        shown.extend(first.saturating_sub(before)..=(end + after).min(last));
    }

    let lines: Vec<&str> = text.lines().collect();
    let numbers = args.numbers.unwrap_or(true);
    let mut out = Vec::new();
    let mut previous = None;
    for index in shown {
        if previous.is_some_and(|previous: usize| index > previous + 1) {
            out.push("--".to_owned());
        }
        previous = Some(index);
        let line = lines.get(index).copied().unwrap_or_default();
        out.push(if numbers {
            format!("{file}:{}:{line}", index + 1)
        } else {
            format!("{file}:{line}")
        });
    }

    out
}
