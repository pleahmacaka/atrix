use std::collections::{BTreeSet, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use atrix_client::extensions::Extensions;
use serde::{Deserialize, Serialize};

const NAME: &str = "atrix";

const FLAG: &str = "--mcp";

const RECORD: &str = "outside.json";

const EVERY: Duration = Duration::from_secs(10);

const LIMIT: Duration = Duration::from_secs(60);

const POLL: Duration = Duration::from_millis(100);

const RESCAN: Duration = Duration::from_secs(120);

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Record {
    exe: String,
    harnesses: BTreeSet<String>,
}

impl Record {
    fn load(dir: &Path) -> Self {
        std::fs::read_to_string(dir.join(RECORD))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn save(&self, dir: &Path) {
        let saved = serde_json::to_string_pretty(self)
            .map_err(std::io::Error::other)
            .and_then(|text| std::fs::write(dir.join(RECORD), text));

        if let Err(error) = saved {
            log::warn!("cannot record the global Atrix MCP: {error}");
        }
    }
}

pub fn keep(dir: PathBuf, exe: PathBuf) {
    let exe = exe.to_string_lossy().into_owned();

    std::thread::spawn(move || {
        let mut last = None;
        let mut installed = Vec::new();
        let mut scanned: Option<Instant> = None;

        loop {
            let registered = Record::load(&dir);
            let on = enabled(&dir);
            let stale = scanned.is_none_or(|at| at.elapsed() >= RESCAN);
            if (on || !registered.harnesses.is_empty()) && stale {
                installed = scan();
                scanned = Some(Instant::now());
            }
            let wanted = Record {
                exe: exe.clone(),
                harnesses: if on {
                    supported(&installed)
                } else {
                    BTreeSet::new()
                },
            };

            if last.as_ref() != Some(&wanted) {
                let settled = settle(&registered, &wanted, &installed);
                if settled != registered {
                    settled.save(&dir);
                }
                last = Some(wanted);
            }

            std::thread::sleep(EVERY);
        }
    });
}

fn enabled(dir: &Path) -> bool {
    let chosen = std::fs::read_to_string(dir.join("settings.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|settings| settings.get("atrix_mcp")?.as_bool())
        .unwrap_or(true);

    chosen && Extensions::load(dir).atrix.global
}

fn scan() -> Vec<tackroom::Detected> {
    let mut seen = HashSet::new();

    tackroom::scan(tackroom::HARNESSES.iter())
        .into_iter()
        .filter(|detected| detected.install.scope == tackroom::Scope::Global)
        .filter(|detected| removed(detected.install.harness.id).is_some())
        .filter(|detected| seen.insert(detected.install.harness.id))
        .collect()
}

fn supported(installed: &[tackroom::Detected]) -> BTreeSet<String> {
    installed
        .iter()
        .map(|detected| detected.install.harness.id.to_owned())
        .collect()
}

fn settle(registered: &Record, wanted: &Record, installed: &[tackroom::Detected]) -> Record {
    let mut kept = BTreeSet::new();
    let every: BTreeSet<&String> = registered
        .harnesses
        .iter()
        .chain(&wanted.harnesses)
        .collect();

    for harness in every {
        let Some(detected) = installed
            .iter()
            .find(|detected| detected.install.harness.id == harness.as_str())
        else {
            continue;
        };
        let had = registered.harnesses.contains(harness);
        let current = had && registered.exe == wanted.exe;

        if !wanted.harnesses.contains(harness) {
            if let Err(error) = run(detected, &remove_args(harness)) {
                log::warn!("cannot remove the Atrix MCP from {harness}: {error}");
            }
            continue;
        }
        if current {
            kept.insert(harness.clone());
            continue;
        }

        let _ = run(detected, &remove_args(harness));
        match add_args(harness, &wanted.exe).map(|args| run(detected, &args)) {
            Some(Ok(())) => {
                log::info!("added the Atrix MCP to {harness}");
                kept.insert(harness.clone());
            }
            Some(Err(error)) => log::warn!("cannot add the Atrix MCP to {harness}: {error}"),
            None => {}
        }
    }

    Record {
        exe: wanted.exe.clone(),
        harnesses: kept,
    }
}

fn add_args(harness: &str, exe: &str) -> Option<Vec<String>> {
    let args = match harness {
        "claude-code" | "devin" => vec!["mcp", "add", "--scope", "user", NAME, "--", exe, FLAG],
        "codex" | "antigravity" | "pi" => vec!["mcp", "add", NAME, "--", exe, FLAG],
        _ => return None,
    };

    Some(args.into_iter().map(str::to_owned).collect())
}

fn removed(harness: &str) -> Option<&'static [&'static str]> {
    match harness {
        "claude-code" | "devin" => Some(&["mcp", "remove", "--scope", "user", NAME]),
        "codex" | "antigravity" | "pi" => Some(&["mcp", "remove", NAME]),
        _ => None,
    }
}

fn remove_args(harness: &str) -> Vec<String> {
    removed(harness)
        .unwrap_or_default()
        .iter()
        .map(|arg| (*arg).to_owned())
        .collect()
}

fn run(detected: &tackroom::Detected, args: &[String]) -> Result<(), String> {
    let mut command = detected.install.command();
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = command.spawn().map_err(|error| error.to_string())?;
    let stderr = child.stderr.take().map(|mut stderr| {
        std::thread::spawn(move || {
            let mut said = String::new();
            let _ = stderr.read_to_string(&mut said);
            said
        })
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if started.elapsed() < LIMIT => std::thread::sleep(POLL),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };

    let Some(status) = status else {
        return Err("did not finish in time".to_owned());
    };
    if status.success() {
        return Ok(());
    }

    let said = stderr
        .and_then(|reader| reader.join().ok())
        .unwrap_or_default();
    let said = said.trim();

    Err(if said.is_empty() {
        format!("exited with {status}")
    } else {
        said.to_owned()
    })
}
