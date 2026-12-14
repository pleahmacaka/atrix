use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use anyhow::Context as _;
use atrix_client::{Agent as Installed, Limit, Spend};
use semver::Version;

const LOOKUP_TIMEOUT: Duration = Duration::from_secs(10);

pub fn harnesses() -> Vec<String> {
    launchable().into_iter().map(|(id, _)| id).collect()
}

pub(crate) fn launchable() -> Vec<(String, tackroom::Detected)> {
    global()
        .into_iter()
        .map(|detected| (detected.install.harness.id.to_owned(), detected))
        .chain(crate::profiles::installed())
        .collect()
}

fn global() -> Vec<tackroom::Detected> {
    let mut seen = HashSet::new();

    tackroom::scan(tackroom::HARNESSES.iter())
        .into_iter()
        .filter(|detected| detected.acp_command().is_some())
        .filter(|detected| seen.insert(detected.install.harness.id))
        .collect()
}

pub fn agents() -> Vec<Installed> {
    parallel(&global(), |detected| {
        std::thread::scope(|scope| {
            let usage = scope.spawn(|| detected.usage());
            let installed = describe(detected, detected.install.harness.id);

            metered(installed, usage.join().ok().flatten())
        })
    })
    .into_iter()
    .flatten()
    .collect()
}

pub(crate) fn parallel<T: Sync, R: Send>(
    items: &[T],
    read: impl Fn(&T) -> R + Sync,
) -> Vec<Option<R>> {
    std::thread::scope(|scope| {
        let reads: Vec<_> = items
            .iter()
            .map(|item| scope.spawn(|| read(item)))
            .collect();

        reads.into_iter().map(|read| read.join().ok()).collect()
    })
}

pub(crate) fn describe(detected: &tackroom::Detected, harness: &str) -> Installed {
    let install = &detected.install;
    let account = detected.account().unwrap_or(tackroom::Account {
        email: None,
        plan: None,
    });

    Installed {
        harness: harness.to_owned(),
        version: install.version.clone(),
        email: account.email,
        plan: account.plan,
        update: install
            .version
            .as_deref()
            .filter(|_| managed(install))
            .and_then(|version| newer(install.harness, version)),
        skills: install.harness.takes_skills(),
        ..Installed::default()
    }
}

fn metered(installed: Installed, usage: Option<tackroom::Usage>) -> Installed {
    let Some(usage) = usage else {
        return installed;
    };

    Installed {
        limits: usage.windows.iter().map(limit).collect(),
        spend: usage.cost.map(|cost| Spend {
            usd: cost.usd,
            tokens: cost.tokens,
            since: cost.since,
        }),
        ..installed
    }
}

fn limit(window: &tackroom::UsageWindow) -> Limit {
    let label = match &window.kind {
        tackroom::WindowKind::Session => "Session".to_owned(),
        tackroom::WindowKind::Weekly => "Week".to_owned(),
        tackroom::WindowKind::WeeklyModel(model) => format!("Week {model}"),
        tackroom::WindowKind::Minutes(minutes) if minutes % 1440 == 0 => {
            format!("{} days", minutes / 1440)
        }
        tackroom::WindowKind::Minutes(minutes) if minutes % 60 == 0 => {
            format!("{} hours", minutes / 60)
        }
        tackroom::WindowKind::Minutes(minutes) => format!("{minutes} minutes"),
    };

    Limit {
        label,
        used: window.used_percent,
        resets_at: window.resets_at,
        minutes: Some(minutes(&window.kind)),
    }
}

fn minutes(kind: &tackroom::WindowKind) -> u64 {
    match kind {
        tackroom::WindowKind::Session => 300,
        tackroom::WindowKind::Weekly | tackroom::WindowKind::WeeklyModel(_) => 10_080,
        tackroom::WindowKind::Minutes(minutes) => *minutes,
    }
}

pub fn upgrade(harness: &str) -> anyhow::Result<&'static str> {
    let detected = tackroom::scan(tackroom::HARNESSES.iter())
        .into_iter()
        .find(|detected| detected.install.harness.id == harness && detected.acp_command().is_some())
        .with_context(|| format!("{harness} is not installed"))?;
    let install = detected.install;
    anyhow::ensure!(
        managed(&install),
        "{harness} was not installed through its package manager"
    );
    tackroom::install(install.harness, install.scope, None)?;

    Ok(install.harness.id)
}

fn managed(install: &tackroom::Install) -> bool {
    match (&install.scope, install.harness.package) {
        (tackroom::Scope::Portable(_), _) => true,
        (tackroom::Scope::Global, tackroom::Package::Npm(package)) => {
            npm_owned(&install.bin, package)
        }
        (tackroom::Scope::Global, _) => false,
    }
}

fn npm_owned(bin: &Path, package: &str) -> bool {
    let module = Path::new("node_modules").join(package);
    let beside = bin.parent().map(|dir| dir.join(&module));
    let under = bin
        .parent()
        .and_then(Path::parent)
        .map(|prefix| prefix.join("lib").join(&module));

    beside.into_iter().chain(under).any(|dir| dir.exists())
        || bin.ancestors().any(|dir| dir.ends_with(&module))
}

fn newer(harness: &tackroom::Harness, installed: &str) -> Option<String> {
    let latest = latest(harness)?;
    let current = Version::parse(installed).ok()?;

    (Version::parse(&latest).ok()? > current).then_some(latest)
}

fn latest(harness: &tackroom::Harness) -> Option<String> {
    let (url, field) = match harness.package {
        tackroom::Package::Npm(package) => (
            format!("https://registry.npmjs.org/{package}/latest"),
            "/version",
        ),
        tackroom::Package::Uv(package) => (
            format!("https://pypi.org/pypi/{package}/json"),
            "/info/version",
        ),
        tackroom::Package::Registry(_) | tackroom::Package::Manifest { .. } => return None,
    };
    let body: serde_json::Value = ureq::get(&url)
        .config()
        .timeout_global(Some(LOOKUP_TIMEOUT))
        .build()
        .call()
        .ok()?
        .body_mut()
        .read_json()
        .ok()?;

    body.pointer(field)?.as_str().map(str::to_owned)
}
