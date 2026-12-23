use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use anyhow::Context as _;
use atrix_client::{Agent as Installed, Limit, Spend};
use semver::Version;

const LOOKUP_TIMEOUT: Duration = Duration::from_secs(10);

const LATEST_TTL: Duration = Duration::from_secs(3600);

const RESCAN: Duration = Duration::from_secs(120);

const SCAN_TTL: Duration = Duration::from_secs(30 * 60);

const LATE_TRIES: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(30),
    Duration::from_secs(120),
];

type Latest = BTreeMap<&'static str, (Instant, Option<String>)>;

static LATEST: Mutex<Latest> = Mutex::new(BTreeMap::new());

static STRANDED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

type Launchable = Vec<(String, tackroom::Detected)>;

type Traces = Vec<(PathBuf, Option<SystemTime>)>;

type Versions = BTreeMap<PathBuf, (u64, Option<SystemTime>, String)>;

struct Scan {
    born: Instant,
    checked: Instant,
    traces: Traces,
    installed: Vec<tackroom::Detected>,
    launchable: Launchable,
}

static SCANNED: Mutex<Option<Scan>> = Mutex::new(None);

static SCANNING: Mutex<()> = Mutex::new(());

static VERSIONS: Mutex<Versions> = Mutex::new(BTreeMap::new());

static LISTED: Mutex<Option<(Instant, Vec<Installed>)>> = Mutex::new(None);

static LISTING: Mutex<()> = Mutex::new(());

static ROUND: AtomicU64 = AtomicU64::new(0);

pub fn harnesses() -> Vec<String> {
    scanned(|scan| scan.launchable.iter().map(|(id, _)| id.clone()).collect())
}

pub(crate) fn launchable() -> Launchable {
    scanned(|scan| scan.launchable.clone())
}

pub(crate) fn installed() -> Vec<tackroom::Detected> {
    scanned(|scan| scan.installed.clone())
}

pub(crate) fn known() -> bool {
    crate::lock(&SCANNED).is_some()
}

fn scanned<R>(read: impl Fn(&Scan) -> R) -> R {
    if let Some(scan) = crate::lock(&SCANNED).as_mut() {
        if scan.checked.elapsed() >= RESCAN {
            scan.checked = Instant::now();
            std::thread::spawn(freshen);
        }

        return read(scan);
    }

    let _one = crate::lock(&SCANNING);
    if let Some(scan) = crate::lock(&SCANNED).as_ref() {
        return read(scan);
    }

    let round = round();
    let fresh = scan(round);
    let answer = read(&fresh);
    keep(&SCANNED, fresh, round);

    answer
}

fn round() -> u64 {
    ROUND.load(Ordering::Acquire)
}

fn keep<T>(place: &Mutex<Option<T>>, fresh: T, round: u64) {
    let mut kept = crate::lock(place);
    if round == self::round() {
        *kept = Some(fresh);
    }
}

fn freshen() {
    let _one = crate::lock(&SCANNING);
    let Some((born, traces)) = crate::lock(&SCANNED)
        .as_ref()
        .map(|scan| (scan.born, scan.traces.clone()))
    else {
        return;
    };
    let untouched = traces.iter().all(|(path, at)| touched(path) == *at);
    if untouched && born.elapsed() < SCAN_TTL {
        return;
    }

    let round = round();
    let fresh = scan(round);
    keep(&SCANNED, fresh, round);
}

fn touched(path: &Path) -> Option<SystemTime> {
    path.metadata().and_then(|meta| meta.modified()).ok()
}

fn scan(round: u64) -> Scan {
    let mut installed = tackroom::scan(tackroom::HARNESSES.iter());
    recall(round, &mut installed);

    let ready = ready(&installed);
    let late: Vec<_> = ready
        .iter()
        .filter(|detected| detected.install.version.is_none())
        .map(|detected| detected.install.harness)
        .collect();
    if !late.is_empty() {
        std::thread::spawn(move || learn(round, late));
    }

    let launchable: Launchable = ready
        .into_iter()
        .map(|detected| (detected.install.harness.id.to_owned(), detected))
        .chain(crate::profiles::installed())
        .collect();

    let path = std::env::var_os("PATH").unwrap_or_default();
    let bins = launchable
        .iter()
        .flat_map(|(_, detected)| detected.adapter.iter().chain([&detected.install.bin]));
    // an install or an upgrade renames a file into one of these folders
    let places: BTreeSet<PathBuf> = std::env::split_paths(&path)
        .chain(
            bins.flat_map(|bin| [Some(bin.clone()), bin.parent().map(Path::to_owned)])
                .flatten(),
        )
        .collect();
    let traces = places
        .into_iter()
        .map(|path| {
            let at = touched(&path);
            (path, at)
        })
        .collect();

    Scan {
        born: Instant::now(),
        checked: Instant::now(),
        traces,
        installed,
        launchable,
    }
}

fn recall<'a>(round: u64, found: impl IntoIterator<Item = &'a mut tackroom::Detected>) {
    let mut known = crate::lock(&VERSIONS);
    for detected in found {
        let install = &mut detected.install;
        let at = touched(&install.bin);
        if let Some(version) = &install.version {
            known.insert(install.bin.clone(), (round, at, version.clone()));
        } else {
            install.version = known
                .get(&install.bin)
                .filter(|(then, before, _)| (*then, *before) == (round, at))
                .map(|(_, _, version)| version.clone());
        }
    }
}

// a scan starts every harness at once with one 3 s limit, so on a busy computer some need a turn alone
fn learn(round: u64, mut late: Vec<&'static tackroom::Harness>) {
    for wait in LATE_TRIES {
        std::thread::sleep(wait);

        let before = late.len();
        late.retain(|harness| {
            let mut found = tackroom::scan([*harness]);
            recall(round, &mut found);

            found
                .iter()
                .find(|detected| detected.acp_command().is_some())
                .is_some_and(|detected| detected.install.version.is_none())
        });
        if round != self::round() {
            return;
        }
        if late.len() < before {
            let one = crate::lock(&SCANNING);
            if let Some(scan) = crate::lock(&SCANNED).as_mut() {
                let launchable = scan.launchable.iter_mut().map(|(_, detected)| detected);
                recall(round, scan.installed.iter_mut().chain(launchable));
            }
            drop(one);
            list();
        }
        if late.is_empty() {
            return;
        }
    }
}

pub(crate) async fn find(harness: &str) -> anyhow::Result<tackroom::Detected> {
    let known = crate::lock(&SCANNED)
        .iter()
        .flat_map(|scan| &scan.launchable)
        .find(|(id, _)| id == harness)
        .map(|(_, detected)| detected.clone());
    let there = |detected: &tackroom::Detected| {
        detected.install.bin.exists() && detected.adapter.as_ref().is_none_or(|bin| bin.exists())
    };
    if let Some(detected) = known.filter(there) {
        return Ok(detected);
    }
    let harness = harness.to_owned();

    tokio::task::spawn_blocking(move || crate::profiles::detect(&harness)).await?
}

pub(crate) fn rescan() {
    ROUND.fetch_add(1, Ordering::AcqRel);
    *crate::lock(&SCANNED) = None;
    *crate::lock(&LISTED) = None;
    std::thread::spawn(agents);
}

fn ready(installed: &[tackroom::Detected]) -> Vec<tackroom::Detected> {
    let mut seen = HashSet::new();
    let (ready, stranded): (Vec<_>, Vec<_>) = installed
        .iter()
        .cloned()
        .partition(|detected| detected.acp_command().is_some());
    let ready: Vec<_> = ready
        .into_iter()
        .filter(|detected| seen.insert(detected.install.harness.id))
        .collect();

    for detected in &stranded {
        if !seen.contains(detected.install.harness.id) {
            warn_stranded(detected.install.harness.id, detected);
        }
    }

    ready
}

pub(crate) fn warn_stranded(id: &str, detected: &tackroom::Detected) {
    let tackroom::Acp::Adapter { bin, .. } = detected.install.harness.acp else {
        return;
    };
    let fresh = STRANDED
        .lock()
        .is_ok_and(|mut warned| warned.insert(id.to_owned()));

    if fresh {
        log::warn!(
            "{id} is installed at {} but its ACP adapter {bin} was not found, so its sessions are not listed",
            detected.install.bin.display()
        );
    }
}

pub fn agents() -> Vec<Installed> {
    if let Some(agents) = listed() {
        return agents;
    }
    let _one = crate::lock(&LISTING);

    listed().unwrap_or_else(list)
}

fn listed() -> Option<Vec<Installed>> {
    let mut listed = crate::lock(&LISTED);
    let (at, agents) = listed.as_mut()?;
    if at.elapsed() >= RESCAN {
        *at = Instant::now();
        std::thread::spawn(list);
    }

    Some(agents.clone())
}

fn list() -> Vec<Installed> {
    let round = round();
    scanned(|_| ());
    freshen();

    let agents: Vec<_> = parallel(&ready(&installed()), |detected| {
        std::thread::scope(|scope| {
            let usage = scope.spawn(|| detected.usage());
            let installed = describe(detected, detected.install.harness.id);

            metered(installed, usage.join().ok().flatten())
        })
    })
    .into_iter()
    .flatten()
    .collect();
    keep(&LISTED, (Instant::now(), agents.clone()), round);

    agents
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
    rescan();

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
    let known = LATEST.lock().ok().and_then(|cache| {
        let (at, latest) = cache.get(harness.id)?;

        (at.elapsed() < LATEST_TTL).then(|| latest.clone())
    });
    if let Some(latest) = known {
        return latest;
    }

    let latest = lookup(harness);
    if let Ok(mut cache) = LATEST.lock() {
        cache.insert(harness.id, (Instant::now(), latest.clone()));
    }

    latest
}

fn lookup(harness: &tackroom::Harness) -> Option<String> {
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
