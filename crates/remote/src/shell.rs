use std::time::Duration;

use crate::files::{inside, resolve};
use crate::link::Link;
use crate::{Session, args, lock, multiline, quote};

const TIMEOUT: u64 = 120_000;

const TIMEOUT_MAX: u64 = 600_000;

const SEARCH_TIMEOUT: Duration = Duration::from_secs(60);

const OUTPUT_MAX: usize = 30_000;

const GLOB_MAX: usize = 100;

const MARK: &str = "\n\u{1e}";

pub async fn bash(link: &Link, session: &mut Session, args: args::Bash) -> Result<String, String> {
    let cwd = session.cwd.clone().unwrap_or_else(|| link.root.clone());
    let enter = format!("cd {} 2>/dev/null || cd {}", quote(&cwd), quote(&link.root));
    let command = quote(&args.command);

    if args.run_in_background {
        let script = format!("{enter}\nexec 2>&1\neval {command} </dev/null");
        let id = link.spawn(&script).await.map_err(failed)?;
        return Ok(format!(
            "Started in the background as {id}. Read its output with BashOutput."
        ));
    }

    let script = format!(
        "{enter}\neval {command} </dev/null\ns=$?\nprintf '\\n\\036%s\\036%s' \"$s\" \"$(pwd -P)\"\nexit $s"
    );
    let limit = args.timeout.unwrap_or(TIMEOUT).clamp(1, TIMEOUT_MAX);
    let output = link
        .run(&script, Duration::from_millis(limit))
        .await
        .map_err(failed)?;

    let mut stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let mut code = output.code;
    let mut notes = Vec::new();
    if let Some(at) = stdout.rfind(MARK) {
        let trailer = stdout[at + MARK.len()..].to_owned();
        stdout.truncate(at);
        if let Some((status, pwd)) = trailer.split_once('\u{1e}') {
            code = status.trim().parse().ok().or(code);
            if inside(&link.root, pwd.trim()) {
                session.cwd = Some(pwd.trim().to_owned());
            } else {
                session.cwd = None;
                notes.push(format!("Shell cwd was reset to {}", link.root));
            }
        }
    }

    let mut text = stdout.trim_end().to_owned();
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !stderr.trim().is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(stderr.trim_end());
    }
    if output.timed_out {
        notes.push(format!(
            "Command timed out after {limit} ms and was stopped."
        ));
    } else if let Some(code) = code.filter(|code| *code != 0) {
        notes.push(format!("Exit code {code}"));
    }
    for note in notes {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&note);
    }

    Ok(clip(text))
}

pub fn output(link: &Link, args: args::BashOutput) -> Result<String, String> {
    let job = link.job(&args.bash_id).ok_or_else(|| {
        format!(
            "No background shell is named {}; use the id Bash returned.",
            args.bash_id
        )
    })?;
    let mut job = lock(&job);
    let fresh = std::mem::take(&mut job.output);
    let fresh = String::from_utf8_lossy(&fresh);
    let status = match (job.done, &job.signal, job.code) {
        (false, _, _) => "running".to_owned(),
        (true, Some(signal), _) => format!("stopped by signal {signal}"),
        (true, None, Some(code)) => format!("exited with code {code}"),
        (true, None, None) => "exited".to_owned(),
    };

    Ok(clip(format!("Status: {status}\n\n{}", fresh.trim_end())))
}

pub async fn kill(link: &Link, args: args::KillShell) -> Result<String, String> {
    link.kill(&args.shell_id).await.map_err(failed)?;

    Ok(format!("Stopped {}.", args.shell_id))
}

pub async fn grep(link: &Link, args: args::Grep) -> Result<String, String> {
    let path = match &args.path {
        Some(path) => resolve(link, path).await?,
        None => link.root.clone(),
    };
    let mode = args.output_mode.as_deref().unwrap_or("files_with_matches");
    if !["content", "files_with_matches", "count"].contains(&mode) {
        return Err(format!(
            "{mode} is not an output_mode; use content, files_with_matches or count."
        ));
    }

    let mut lines = if args.multiline && !link.rg {
        multiline::grep(link, &args, &path, mode).await?
    } else {
        search(link, &args, &path, mode).await?
    };
    if let Some(limit) = args.head_limit {
        lines.truncate(limit);
    }

    if lines.is_empty() {
        return Ok("No matches found.".to_owned());
    }
    if mode == "files_with_matches" {
        return Ok(clip(format!(
            "Found {} files\n{}",
            lines.len(),
            lines.join("\n")
        )));
    }

    Ok(clip(lines.join("\n")))
}

async fn search(
    link: &Link,
    args: &args::Grep,
    path: &str,
    mode: &str,
) -> Result<Vec<String>, String> {
    let mut command: Vec<String> = if link.rg {
        ["rg", "--no-config", "--color=never", "--no-heading"]
    } else {
        ["grep", "-rIE", "--color=never", "--exclude-dir=.git"]
    }
    .map(str::to_owned)
    .to_vec();
    let mut push = |items: &[&str]| command.extend(items.iter().map(|item| (*item).to_owned()));

    if args.insensitive {
        push(&["-i"]);
    }
    match mode {
        "files_with_matches" => push(&["-l"]),
        "count" => push(&["-c"]),
        _ => {
            if args.numbers.unwrap_or(true) {
                push(&["-n"]);
            }
            for (flag, lines) in [
                ("-A", args.after),
                ("-B", args.before),
                ("-C", args.context),
            ] {
                if let Some(lines) = lines {
                    push(&[flag, &lines.to_string()]);
                }
            }
        }
    }
    match (link.rg, &args.glob, &args.kind) {
        (true, glob, kind) => {
            if let Some(glob) = glob {
                push(&["--glob", glob]);
            }
            if let Some(kind) = kind {
                push(&["--type", kind]);
            }
        }
        (false, glob, kind) => {
            if let Some(glob) = glob {
                push(&[&format!("--include={glob}")]);
            }
            if let Some(kind) = kind {
                push(&[&format!("--include=*.{kind}")]);
            }
        }
    }
    if args.multiline {
        push(&["-U", "--multiline-dotall"]);
    }
    push(&["-e", &args.pattern, "--", path]);

    let script = command
        .iter()
        .map(|part| quote(part))
        .collect::<Vec<_>>()
        .join(" ");
    let output = link.run(&script, SEARCH_TIMEOUT).await.map_err(failed)?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<String> = stdout
        .lines()
        .filter(|line| mode != "count" || !line.ends_with(":0"))
        .map(str::to_owned)
        .collect();

    let stderr = String::from_utf8_lossy(&output.stderr);
    if lines.is_empty() && output.code.is_some_and(|code| code >= 2) && !stderr.trim().is_empty() {
        return Err(stderr.trim().to_owned());
    }

    Ok(lines)
}

pub async fn glob(link: &Link, args: args::Glob) -> Result<String, String> {
    let path = match &args.path {
        Some(path) => resolve(link, path).await?,
        None => link.root.clone(),
    };
    let matcher = globset::GlobBuilder::new(&args.pattern)
        .literal_separator(true)
        .build()
        .map_err(|error| format!("{} is not a valid glob: {error}.", args.pattern))?
        .compile_matcher();

    let root = quote(&path);
    let name = args.pattern.rsplit('/').next().unwrap_or_default();
    let name = if name.is_empty() || name.contains(['{', '}', '[', ']', '\\']) {
        String::new()
    } else {
        format!("-name {} ", quote(name))
    };
    // BSD find has no -printf, so macOS hosts fall back to stat -f
    let script = format!(
        "if find / -maxdepth 0 -printf '' 2>/dev/null; then \
         find {root} -name .git -prune -o -type f {name}-printf '%T@\\t%p\\n' 2>/dev/null; \
         else find {root} -name .git -prune -o -type f {name}-exec stat -f '%m%t%N' {{}} + 2>/dev/null; \
         fi | head -n 100000"
    );
    let output = link.run(&script, SEARCH_TIMEOUT).await.map_err(failed)?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let prefix = format!("{}/", path.trim_end_matches('/'));
    let mut found: Vec<(f64, &str)> = stdout
        .lines()
        .filter_map(|line| {
            let (time, file) = line.split_once('\t')?;
            let relative = if args.pattern.starts_with('/') {
                file
            } else {
                file.strip_prefix(&prefix).unwrap_or(file)
            };
            matcher
                .is_match(relative)
                .then(|| (time.parse().unwrap_or_default(), file))
        })
        .collect();
    found.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(b.1)));

    if found.is_empty() {
        return Ok("No files found".to_owned());
    }
    let total = found.len();
    found.truncate(GLOB_MAX);
    let mut text = found
        .iter()
        .map(|(_, file)| *file)
        .collect::<Vec<_>>()
        .join("\n");
    if total > GLOB_MAX {
        text.push_str(&format!(
            "\n(Showing {GLOB_MAX} of {total} files. Use a narrower path or pattern.)"
        ));
    }

    Ok(text)
}

fn clip(mut text: String) -> String {
    if text.len() <= OUTPUT_MAX {
        return text;
    }

    let mut cut = OUTPUT_MAX;
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    let dropped = text.len() - cut;
    text.truncate(cut);
    text.push_str(&format!("\n... [{dropped} bytes truncated]"));

    text
}

fn failed(error: anyhow::Error) -> String {
    format!("The remote command could not run: {error:#}. Check the connection and retry.")
}
