use std::collections::HashSet;
use std::fs::{File, TryLockError};
use std::io::ErrorKind;
use std::path::Path;

pub(crate) fn live_sessions() -> HashSet<String> {
    let Some(home) = std::env::home_dir() else {
        return HashSet::new();
    };

    let mut live = HashSet::new();
    for root in crate::profiles::homes("claude-code", &home, ".claude") {
        live.extend(claude_live(&root.join("sessions")));
    }
    for root in crate::profiles::homes("codex", &home, ".codex") {
        live.extend(codex_live(&root.join("thread-writer-locks")));
    }

    live
}

fn claude_records(dir: &Path) -> Vec<(sysinfo::Pid, String)> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .filter_map(|path| std::fs::read(path).ok())
        .filter_map(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .filter_map(|record| {
            let pid = u32::try_from(record["pid"].as_u64()?).ok()?;
            let id = record["sessionId"].as_str()?.to_owned();

            Some((sysinfo::Pid::from_u32(pid), id))
        })
        .collect()
}

fn claude_live(dir: &Path) -> HashSet<String> {
    let records = claude_records(dir);
    let pids: Vec<sysinfo::Pid> = records.iter().map(|(pid, _)| *pid).collect();
    let Ok(mut system) = sysinfo::System::new() else {
        return HashSet::new();
    };
    system.refresh_processes_specifics(
        sysinfo::ProcessesToUpdate::Some(&pids),
        true,
        sysinfo::ProcessRefreshKind::nothing(),
    );

    records
        .into_iter()
        .filter(|(pid, _)| system.process(*pid).is_some())
        .map(|(_, id)| id)
        .collect()
}

fn agents_of(session: &str) -> Vec<sysinfo::Pid> {
    let Some(home) = std::env::home_dir() else {
        return Vec::new();
    };

    crate::profiles::homes("claude-code", &home, ".claude")
        .iter()
        .flat_map(|root| claude_records(&root.join("sessions")))
        .filter(|(_, id)| id == session)
        .map(|(pid, _)| pid)
        .collect()
}

pub(crate) fn foreign(session: &str) -> bool {
    !foreign_agents(session).is_empty()
}

pub(crate) fn foreign_agents(session: &str) -> Vec<sysinfo::Pid> {
    let agents = agents_of(session);
    if agents.is_empty() {
        return Vec::new();
    }
    let Ok(mut system) = sysinfo::System::new() else {
        return Vec::new();
    };
    system.refresh_processes_specifics(
        sysinfo::ProcessesToUpdate::All,
        true,
        sysinfo::ProcessRefreshKind::nothing(),
    );

    let me = sysinfo::Pid::from_u32(std::process::id());
    agents
        .into_iter()
        .filter(|agent| {
            system.process(*agent).is_some() && !ancestors(&system, *agent).any(|pid| pid == me)
        })
        .collect()
}

pub(crate) fn alive(pids: &[sysinfo::Pid]) -> bool {
    let Ok(mut system) = sysinfo::System::new() else {
        return false;
    };
    system.refresh_processes_specifics(
        sysinfo::ProcessesToUpdate::Some(pids),
        true,
        sysinfo::ProcessRefreshKind::nothing(),
    );

    pids.iter().any(|pid| system.process(*pid).is_some())
}

pub(crate) fn end_agent(session: &str) {
    let agents = agents_of(session);
    if agents.is_empty() {
        return;
    }

    let Ok(mut system) = sysinfo::System::new() else {
        return;
    };
    system.refresh_processes_specifics(
        sysinfo::ProcessesToUpdate::All,
        true,
        sysinfo::ProcessRefreshKind::nothing(),
    );

    let me = sysinfo::Pid::from_u32(std::process::id());
    for agent in agents {
        let Some(root) = ancestors(&system, agent)
            .take_while(|pid| *pid != me)
            .last()
        else {
            continue;
        };
        if !ancestors(&system, root).any(|pid| pid == me) {
            continue;
        }

        for process in system.processes().values() {
            if ancestors(&system, process.pid()).any(|pid| pid == root) {
                process.kill();
            }
        }
    }
}

fn ancestors(system: &sysinfo::System, pid: sysinfo::Pid) -> impl Iterator<Item = sysinfo::Pid> {
    std::iter::successors(Some(pid), |pid| system.process(*pid)?.parent()).take(32)
}

fn codex_live(dir: &Path) -> HashSet<String> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| held(path))
        .filter_map(|path| {
            let id = path.file_name()?.to_str()?.strip_suffix(".lock")?;

            (!id.starts_with('.')).then(|| id.to_owned())
        })
        .collect()
}

fn held(path: &Path) -> bool {
    match File::options().read(true).write(true).open(path) {
        Ok(file) => matches!(file.try_lock(), Err(TryLockError::WouldBlock)),
        Err(error) => error.kind() != ErrorKind::NotFound,
    }
}
