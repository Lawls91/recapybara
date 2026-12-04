//! Spawning the user's own `claude -p`.
use serde_json::{json, Value};
use std::{
    ffi::OsString,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicU32, AtomicUsize, Ordering},
        mpsc, Mutex, OnceLock,
    },
    time::{Duration, Instant},
};

/// A run still going after this is stopped and fails, so one hung run can't stall the scheduler (fetches, refreshes).
pub const RUN_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// `claude --version` gets this long.
pub const VERSION_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone)]
pub struct ClaudeRun {
    /// What the run is for, as `runs.jsonl` names it: `refresh`, `backfill`, `search`, `read retry`, `chat`, `fetch` or
    /// `summary`.
    pub kind: &'static str,
    pub prompt: String,
    pub model: String,
    /// Empty: no tool is pre-approved, so `dontAsk` denies every tool.
    pub allowed_tools: &'static [&'static str],
    /// Tools whose PostToolUse and PostToolUseFailure payloads the run's capture hook hands to the app.
    pub capture: &'static [&'static str],
    /// Run-specific flags, e.g. `--json-schema`.
    pub args: Vec<String>,
    /// Extra child environment, e.g. `MAX_MCP_OUTPUT_TOKENS`.
    pub env: &'static [(&'static str, &'static str)],
    pub stdin: String,
    /// How long it may run before it is stopped (`RUN_TIMEOUT`; tests shorten it).
    pub timeout: Duration,
}

/// `claude` in the first PATH directory holding it as a program or a `.cmd`/`.bat` shim, in PATHEXT order. An empty
/// `pathext` (off Windows) looks for plain `claude`, an executable file. Resolved here so the spawn never goes through a
/// shell (the prompt and schema are on argv).
pub fn find_on(path: &std::ffi::OsStr, pathext: &str) -> Option<std::path::PathBuf> {
    let exts: Vec<String> = if pathext.is_empty() {
        vec![String::new()]
    } else {
        pathext
            .split(';')
            .map(|e| e.trim().to_ascii_lowercase())
            .filter(|e| [".com", ".exe", ".bat", ".cmd"].contains(&e.as_str()))
            .collect()
    };
    std::env::split_paths(path)
        .flat_map(|dir| exts.iter().map(move |e| dir.join(format!("claude{e}"))))
        .find(|p| runnable(p))
}

#[cfg(windows)]
fn runnable(p: &Path) -> bool {
    p.is_file()
}

#[cfg(not(windows))]
fn runnable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// `RECAPYBARA_CLAUDE` if set, else `claude` found on PATH. Unfound, plain `claude`: the spawn
/// then fails as not found.
pub fn program() -> OsString {
    if let Some(p) = std::env::var_os("RECAPYBARA_CLAUDE").filter(|p| !p.is_empty()) {
        return p;
    }
    let pathext = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
    std::env::var_os("PATH")
        .and_then(|path| find_on(&path, if cfg!(windows) { &pathext } else { "" }))
        .map(Into::into)
        .unwrap_or_else(|| "claude".into())
}

/// Where Claude Code's installers put `claude` (and Homebrew its `node`), for a Mac app started from Finder or at login,
/// whose PATH is only the system's.
#[cfg(target_os = "macos")]
fn known_dirs(home: &Path) -> Vec<PathBuf> {
    vec![home.join(".local/bin"), home.join(".claude/local"), "/opt/homebrew/bin".into(), "/usr/local/bin".into()]
}

/// `parts`' directories in order, each once, empty entries dropped.
pub fn merge_paths(parts: &[OsString]) -> OsString {
    let mut seen: Vec<PathBuf> = vec![];
    for p in parts {
        for d in std::env::split_paths(p) {
            if !d.as_os_str().is_empty() && !seen.contains(&d) {
                seen.push(d);
            }
        }
    }
    std::env::join_paths(seen).unwrap_or_default()
}

/// The PATH the user's shell sets up as Terminal opens it, interactive and login (`$SHELL -ilc`, as VS Code resolves
/// it): zsh reads `.zprofile` and `.zshrc` both, so a PATH set in either (nvm's, an npm-global `claude`) is found.
/// None if it can't be read within `limit`. `envs` is extra child environment (tests point ZDOTDIR elsewhere).
#[cfg(target_os = "macos")]
fn login_shell_path(shell: &OsString, envs: &[(&str, &std::ffi::OsStr)], limit: Duration) -> Option<OsString> {
    let mut cmd = Command::new(shell);
    // A marker around PATH, so a profile that prints a banner (or a prompt, being interactive) can't corrupt it; no
    // stdin, so one that asks for input reads end-of-file, and `limit` stops one that hangs.
    cmd.args(["-i", "-l", "-c", "printf '<<%s>>' \"$PATH\""]).envs(envs.iter().copied()).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let out = cmd.spawn().and_then(|c| finish(c, limit)).ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let inner = text.rsplit_once("<<")?.1.split_once(">>")?.0;
    Some(OsString::from(inner)).filter(|p| !p.is_empty())
}

/// At start on macOS: PATH becomes the login shell's, then the inherited one, then the known install dirs. A Mac app
/// started from Finder or at login inherits only the system PATH, which finds neither `claude` nor the `node` its hooks
/// and MCP servers need. Called before any thread starts.
#[cfg(target_os = "macos")]
pub fn fix_gui_path(home: &Path) {
    let shell = std::env::var_os("SHELL").filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/zsh".into());
    let mut parts: Vec<OsString> = login_shell_path(&shell, &[], Duration::from_secs(5)).into_iter().collect();
    parts.extend(std::env::var_os("PATH"));
    parts.extend(known_dirs(home).into_iter().map(OsString::from));
    std::env::set_var("PATH", merge_paths(&parts));
}

/// `claude --version`, trimmed, for the meeting metadata. None when it can't be run.
pub fn version(program: &OsString) -> Option<String> {
    version_within(program, VERSION_TIMEOUT)
}

static VERSION: OnceLock<Option<String>> = OnceLock::new();

/// `version`, run once per app session, its answer (none included) kept: the first caller runs it and any caller
/// meanwhile waits for that answer, so parallel fetches never run it twice and a failing one is paid once.
// ponytail: a Claude Code upgrade, or a fixed install, is recorded from the next app start.
pub fn session_version(program: &OsString) -> Option<String> {
    once(&VERSION, || version(program))
}

fn once(cell: &OnceLock<Option<String>>, ask: impl FnOnce() -> Option<String>) -> Option<String> {
    cell.get_or_init(ask).clone()
}

/// `f` over `items`, at most `n` at once, the results in `items`' order.
pub fn parallel<T: Sync, R: Send>(items: &[T], n: usize, f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let out: Mutex<Vec<Option<R>>> = Mutex::new(items.iter().map(|_| None).collect());
    std::thread::scope(|s| {
        for _ in 0..n.min(items.len()) {
            s.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::SeqCst);
                let Some(item) = items.get(i) else { break };
                let r = f(item);
                out.lock().unwrap_or_else(|e| e.into_inner())[i] = Some(r);
            });
        }
    });
    out.into_inner().unwrap_or_else(|e| e.into_inner()).into_iter().map(|r| r.expect("every item ran")).collect()
}

/// `version`, stopped after `limit`.
pub fn version_within(program: &OsString, limit: Duration) -> Option<String> {
    let mut cmd = Command::new(program);
    cmd.arg("--version").env_remove("ANTHROPIC_API_KEY").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    crate::platform::no_console(&mut cmd);
    let out = cmd.spawn().and_then(|c| finish(c, limit)).ok().filter(|o| o.status.success())?;
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string()).filter(|v| !v.is_empty())
}

/// Reads a child's pipe to its end on its own thread.
fn drain<R: io::Read + Send + 'static>(r: Option<R>) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    if let Some(mut r) = r {
        std::thread::spawn(move || {
            let mut b = vec![];
            let _ = r.read_to_end(&mut b);
            let _ = tx.send(b);
        });
    }
    rx
}

/// Waits for `child` while its stdout and stderr drain. Past `limit` it is killed through its own handle and the run
/// fails as timed out.
fn finish(mut child: Child, limit: Duration) -> io::Result<std::process::Output> {
    let (out, err) = (drain(child.stdout.take()), drain(child.stderr.take()));
    let deadline = Instant::now() + limit;
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(io::ErrorKind::TimedOut, format!("claude was stopped after {} s with no answer", limit.as_secs())));
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    // ponytail: a grandchild holding a pipe open after claude exits can't stall the app; its output is cut at 5 s.
    let take = |rx: mpsc::Receiver<Vec<u8>>| rx.recv_timeout(Duration::from_secs(5)).unwrap_or_default();
    Ok(std::process::Output { status, stdout: take(out), stderr: take(err) })
}

/// Claude Code's project-folder name for a cwd: every non letter/digit becomes `-`.
pub fn slug(path: &Path) -> String {
    path.to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// The project folder Claude Code uses for a run in `cwd`: `slug` of the cwd as the child sees it. On macOS that is
/// the resolved path (`/var/folders/…` is a link to `/private/var/folders/…`); on Windows the path as given.
pub fn project_name(cwd: &Path) -> String {
    #[cfg(not(windows))]
    if let Ok(real) = fs::canonicalize(cwd) {
        return slug(&real);
    }
    slug(cwd)
}

/// What a run gave back: its stdout, and the raw hook payloads its capture hook recorded, never via the model.
#[derive(Debug, Default)]
pub struct Output {
    pub stdout: String,
    pub captured: Vec<Value>,
}

impl From<String> for Output {
    fn from(stdout: String) -> Self {
        Output { stdout, captured: vec![] }
    }
}

/// Per-run `--settings`: on PostToolUse and PostToolUseFailure of `tools`, the hook shell (Git Bash on Windows, `sh`
/// elsewhere, as Claude Code runs hooks) writes the payload on stdin to its own new file in `dir`. No app process, no model in between.
pub fn capture_settings(dir: &Path, tools: &[&str]) -> String {
    let template = format!("{}/XXXXXXXX", dir.to_string_lossy().replace('\\', "/"));
    // Single-quoted for bash, so spaces and `$` in the path stay literal; a `'` closes, escapes and reopens.
    let command = format!("cat > \"$(mktemp '{}')\"", template.replace('\'', r"'\''"));
    let group = json!([{ "matcher": tools.join("|"), "hooks": [{ "type": "command", "command": command }] }]);
    json!({ "hooks": { "PostToolUse": group, "PostToolUseFailure": group } }).to_string()
}

/// Every payload file in `dir`, parsed; unparsable ones are dropped. Then `dir` is deleted.
fn take_captured(dir: &Path) -> Vec<Value> {
    let found = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| serde_json::from_slice(&fs::read(e.path()).ok()?).ok())
        .collect();
    let _ = fs::remove_dir_all(dir);
    found
}

/// Claude Code's project folders for this run: the slug of `runs_dir`, plus the folder holding a hook
/// payload's `transcript_path` (the ground truth) when that is a direct child of `~/.claude/projects`.
pub fn project_dirs(home: &Path, runs_dir: &Path, captured: &[Value]) -> Vec<PathBuf> {
    let projects = home.join(".claude").join("projects");
    // ASCII-only lowering keeps byte offsets, so `folder` can be cut from the payload's own spelling.
    let norm = |s: &str| s.replace('/', "\\").to_ascii_lowercase();
    let prefix = norm(&format!("{}\\", projects.display()));
    let mut dirs = vec![projects.join(project_name(runs_dir))];
    for tp in captured.iter().filter_map(|p| p["transcript_path"].as_str()) {
        let Some(rest) = norm(tp).strip_prefix(&prefix).map(|r| tp[tp.len() - r.len()..].replace('/', "\\")) else { continue };
        // Exactly `<folder>\<file>`, the folder in slug()'s alphabet only: Win32 strips trailing dots and spaces, so
        // "..." or " " would name projects itself, and "C:" is drive-relative.
        if let Some((folder, file)) = rest.split_once('\\') {
            let d = projects.join(folder);
            let slug_like = !folder.is_empty() && folder.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
            if !file.is_empty() && !file.contains('\\') && slug_like && !dirs.contains(&d) {
                dirs.push(d);
            }
        }
    }
    dirs
}

static RUN_SEQ: AtomicU32 = AtomicU32::new(0);

/// Runs going now, and the project folders waiting for none to be. Every run shares one project folder, so it is
/// deleted only when no other run uses it; the lock also keeps a run from starting between that check and the delete.
static IN_FLIGHT: Mutex<(usize, Vec<PathBuf>)> = Mutex::new((0, vec![]));

fn in_flight() -> std::sync::MutexGuard<'static, (usize, Vec<PathBuf>)> {
    IN_FLIGHT.lock().unwrap_or_else(|e| e.into_inner())
}

/// Counts a run as going until dropped.
struct InFlight;

impl InFlight {
    fn start() -> Self {
        in_flight().0 += 1;
        InFlight
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        in_flight().0 -= 1;
    }
}

/// Deletes `d`; a failure other than "not there" is logged with the path, never swallowed.
fn remove(d: &Path) {
    match fs::remove_dir_all(d) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => eprintln!("project-folder cleanup: couldn't delete {}: {e}", d.display()),
        _ => {}
    }
}

/// Deletes `dirs`, and any an earlier run had to leave, unless a run other than the caller's own `mine` (0 or 1) is
/// going: then they wait for the next call that finds none. Returns whether it deleted.
fn remove_if_idle(dirs: &[PathBuf], mine: usize) -> bool {
    let mut f = in_flight();
    for d in dirs {
        if !f.1.contains(d) {
            f.1.push(d.clone());
        }
    }
    let idle = f.0 <= mine;
    if idle {
        f.1.drain(..).for_each(|d| remove(&d));
    }
    idle
}

/// Deletes the run's project folders, and again 2 and 10 seconds later in the background, in case something
/// the run started writes there late. Skipped while another run is going; the next run's end deletes them then.
fn clean_projects(dirs: Vec<PathBuf>) {
    remove_if_idle(&dirs, 1);
    std::thread::spawn(move || {
        for s in [2, 8] {
            std::thread::sleep(std::time::Duration::from_secs(s));
            remove_if_idle(&dirs, 0);
        }
    });
}

/// Deletes `~/.claude/projects/<slug of runs_dir>` at app start, before any run.
pub fn sweep_project(home: &Path, runs_dir: &Path) {
    remove(&home.join(".claude").join("projects").join(project_name(runs_dir)));
}

/// At startup: deletes every `hooks-*` capture folder a killed run left in `runs_dir`. No run is going yet.
pub fn sweep_captures(runs_dir: &Path) {
    for e in fs::read_dir(runs_dir).into_iter().flatten().flatten() {
        if e.file_name().to_string_lossy().starts_with("hooks-") && e.path().is_dir() {
            remove(&e.path());
        }
    }
}

/// A failed run said shortly, for a card: not found and not signed in get their fix, ending "then `then`.";
/// anything else its first line (stderr's first line), clipped.
pub fn failure(e: &io::Error, then: &str) -> String {
    if e.kind() == io::ErrorKind::NotFound {
        return format!("Claude Code not found. Install it or add it to PATH, then {then}.");
    }
    if is_signed_out(e) {
        return format!("{SIGNED_OUT}, then {then}.");
    }
    first_line(&e.to_string())
}

/// A run refused for want of a sign-in (`signed_out`), carrying Claude Code's words.
#[derive(Debug)]
struct SignedOut(String);

impl std::fmt::Display for SignedOut {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SignedOut {}

/// Whether `e` is a run Claude Code refused for want of a sign-in.
pub fn is_signed_out(e: &io::Error) -> bool {
    e.get_ref().is_some_and(|x| x.is::<SignedOut>())
}

/// A run Claude Code refused for want of a sign-in (`signed_out`), and its fix. Claude Code in WSL keeps its own.
#[cfg(windows)]
pub const SIGNED_OUT: &str = "Claude Code isn't signed in on Windows (signing in under WSL doesn't count). Run claude in a terminal and type /login";
#[cfg(not(windows))]
pub const SIGNED_OUT: &str = "Claude Code isn't signed in. Run claude in Terminal and type /login";

/// The first line of `s`, clipped: what a card shows of raw tool or stderr text.
pub fn first_line(s: &str) -> String {
    clip(s.trim().lines().next().unwrap_or_default())
}

/// The longest reason a card shows, its ellipsis included.
pub const CLIP: usize = 300;

/// `s` in at most CLIP characters: cut at the last space with an ellipsis, or mid-word when that space would drop most
/// of it (one long token, such as a path).
pub fn clip(s: &str) -> String {
    if s.chars().count() <= CLIP {
        return s.into();
    }
    // One character more than is kept, so a word ending right at the limit stays whole.
    let head: String = s.chars().take(CLIP).collect();
    let cut = match head.rfind(char::is_whitespace) {
        Some(i) if head[..i].chars().count() >= CLIP / 2 => &head[..i],
        _ => &head[..head.char_indices().nth(CLIP - 1).unwrap().0],
    };
    format!("{}\u{2026}", cut.trim_end())
}

/// Runs isolated in `runs_dir`, then deletes Claude Code's copies under `home`,
/// whether the run succeeded or not. Returns stdout and the captured hook payloads.
pub fn run(program: &OsString, runs_dir: &Path, home: &Path, run: &ClaudeRun) -> io::Result<Output> {
    fs::create_dir_all(runs_dir).map_err(|e| io::Error::new(e.kind(), format!("create {}: {e}", runs_dir.display())))?;
    let _going = InFlight::start();
    // Whatever an earlier run left late, unless another run is using the folder.
    remove_if_idle(&[home.join(".claude").join("projects").join(project_name(runs_dir))], 1);
    let capture_dir = runs_dir.join(format!("hooks-{}-{}", std::process::id(), RUN_SEQ.fetch_add(1, Ordering::Relaxed)));
    let began = Instant::now();
    let mut cmd = Command::new(program);
    cmd.arg("-p")
        .arg(&run.prompt)
        .args(["--permission-mode", "dontAsk"])
        .args(["--setting-sources", "project"])
        .arg("--no-session-persistence")
        .args(["--output-format", "json"])
        .args(["--model", &run.model])
        .args(&run.args)
        .current_dir(runs_dir)
        .env_remove("ANTHROPIC_API_KEY")
        // Set when the app was started from a Claude Code session; the child is its own session.
        // CLAUDE_CODE_GIT_BASH_PATH stays: Claude Code on Windows needs it.
        .env_remove("CLAUDECODE")
        .env_remove("CLAUDE_CODE_ENTRYPOINT")
        .envs(run.env.iter().copied())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if !run.allowed_tools.is_empty() {
        cmd.args(["--allowedTools", &run.allowed_tools.join(",")]);
    }
    if !run.capture.is_empty() {
        let _ = fs::remove_dir_all(&capture_dir);
        fs::create_dir_all(&capture_dir)?;
        cmd.args(["--settings", &capture_settings(&capture_dir, run.capture)]);
    }
    crate::platform::no_console(&mut cmd);
    let result = cmd.spawn().and_then(|mut child| {
        // Feed stdin on its own thread while stdout/stderr drain, so a large transcript can't deadlock.
        let mut stdin = child.stdin.take().unwrap();
        let input = run.stdin.clone();
        let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
        let out = finish(child, run.timeout);
        // A stopped run's writer may still be blocked on a pipe a grandchild holds (the claude.cmd shim's node):
        // left to end on its own.
        if out.is_ok() {
            let _ = writer.join();
        }
        out
    });
    let captured = if run.capture.is_empty() { vec![] } else { take_captured(&capture_dir) };
    clean_projects(project_dirs(home, runs_dir, &captured));
    let stdout = result.as_ref().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    let r: Value = serde_json::from_str(stdout.trim()).unwrap_or_default();
    let failed = match &result {
        Err(e) => Err(io::Error::new(e.kind(), format!("run {}: {e}", program.to_string_lossy()))),
        Ok(out) => {
            let why = refusal(&r, &out.stderr);
            if signed_out(&r) {
                Err(io::Error::other(SignedOut(why.unwrap_or_else(|| format!("{} {}", r["api_error"], r["api_error_status"])))))
            } else if !out.status.success() {
                Err(io::Error::other(why.map_or_else(|| format!("claude exited with {}", out.status), |w| format!("claude exited with {}: {w}", out.status))))
            } else {
                Ok(())
            }
        }
    };
    let why = match &failed {
        Err(e) => Some(e.to_string()),
        Ok(()) => (r["is_error"] == true).then(|| refusal(&r, &[]).unwrap_or_default()),
    };
    log_run(&runs_dir.parent().unwrap_or(runs_dir).join(RUNS_LOG), run, began.elapsed(), &r, why.as_deref());
    failed.map(|()| Output { stdout, captured })
}

/// Why a run failed, in Claude Code's words: an error result's text, else stderr. None when it gave neither.
fn refusal(r: &Value, stderr: &[u8]) -> Option<String> {
    let said = r["result"].as_str().filter(|_| r["is_error"] == true).map(str::trim).filter(|s| !s.is_empty());
    said.map(Into::into).or_else(|| Some(String::from_utf8_lossy(stderr).trim().to_string()).filter(|s| !s.is_empty()))
}

/// Whether Claude Code refused the run for want of a sign-in: none at all (`no_credential`, "Not logged in · Please
/// run /login", Claude Code 2.1.336), or one the API rejected (401, an expired token).
fn signed_out(r: &Value) -> bool {
    r["is_error"] == true && (r["api_error"] == "no_credential" || r["api_error_status"] == 401 || r["result"].as_str().is_some_and(|t| t.contains("/login")))
}

/// The run log in the app's data folder: one line per run.
pub const RUNS_LOG: &str = "runs.jsonl";
static LOG: Mutex<()> = Mutex::new(());

/// Appends the run's metrics from its `--output-format json` result `r` to `file`: never the prompt or any content.
/// A run with no result (failed, stopped) still gets its line, its metrics null. A failed one also gets `error`, why
/// (`refusal`: Claude Code's error text or stderr, never a reply), clipped. Best effort: a failure is logged.
fn log_run(file: &Path, run: &ClaudeRun, wall: Duration, r: &Value, error: Option<&str>) {
    let mut line = json!({
        "at": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        "kind": run.kind,
        "model": run.model,
        "wall_ms": wall.as_millis() as u64,
        "duration_ms": r["duration_ms"],
        "duration_api_ms": r["duration_api_ms"],
        "num_turns": r["num_turns"],
        "usage": r["usage"],
        "total_cost_usd": r["total_cost_usd"],
        "is_error": r["is_error"],
    });
    if let Some(e) = error {
        line["error"] = json!(clip(e));
    }
    let _one = LOG.lock().unwrap_or_else(|e| e.into_inner());
    let written = fs::OpenOptions::new().create(true).append(true).open(file).and_then(|mut f| writeln!(f, "{line}"));
    if let Err(e) = written {
        eprintln!("runs log: {}: {e}", file.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reason_is_at_most_300_characters_cut_at_a_word_with_an_ellipsis() {
        assert_eq!(clip("short"), "short");
        assert_eq!(clip(&"z".repeat(300)), "z".repeat(300), "300 fits");
        // 60 words of 4 and their spaces fill exactly 300: the 60th word ends at the limit and stays whole.
        let words = "word ".repeat(70);
        assert_eq!(clip(&words), format!("{}\u{2026}", ["word"; 60].join(" ")));
        assert_eq!(clip(&words).chars().count(), 300);
        // A space only in the first half: cut mid-token rather than drop it all.
        let token = format!("Claude couldn't run: {}", "y".repeat(500));
        assert_eq!(clip(&token), format!("Claude couldn't run: {}\u{2026}", "y".repeat(278)));
        assert_eq!(first_line(&format!("{}\nsecond line", "ab ".repeat(120))), format!("{}\u{2026}", ["ab"; 100].join(" ")));
    }

    // Expected values follow folder names observed under ~/.claude/projects: every character but an ASCII letter or
    // digit became "-". The paths are neutral stand-ins of the same shape.
    #[test]
    fn slug_matches_observed_notebook_folder() {
        assert_eq!(
            slug(Path::new(r"C:\Users\alex\OneDrive - Contoso\Notebooks\my-notebook")),
            "C--Users-alex-OneDrive---Contoso-Notebooks-my-notebook"
        );
    }

    #[test]
    fn slug_matches_observed_worktree_folder() {
        let s = slug(Path::new(
            r"C:\Users\alex\AppData\Local\Temp\claude\E--repos-app\00000000-0000-4000-8000-000000000001\scratchpad\gitrepo\.claude\worktrees\happy-otter",
        ));
        assert!(s.contains("gitrepo--claude-worktrees"), "{s}");
        assert_eq!(s, "C--Users-alex-AppData-Local-Temp-claude-E--repos-app-00000000-0000-4000-8000-000000000001-scratchpad-gitrepo--claude-worktrees-happy-otter");
    }

    fn temp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("mc-find-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[cfg(windows)] // PATHEXT lookup; off Windows, find_on looks for plain `claude` (tested below)
    #[test]
    fn claude_is_found_on_path_as_exe_or_cmd_shim() {
        let (a, b) = (temp("a"), temp("b"));
        fs::write(b.join("claude.cmd"), "@echo off").unwrap();
        let path = std::env::join_paths([&a, &b]).unwrap();
        assert_eq!(find_on(&path, ".COM;.EXE;.BAT;.CMD"), Some(b.join("claude.cmd")), "npm-style shim");
        fs::write(a.join("claude.exe"), "").unwrap();
        fs::write(b.join("claude.exe"), "").unwrap();
        assert_eq!(find_on(&path, ".COM;.EXE;.BAT;.CMD"), Some(a.join("claude.exe")), "first PATH entry wins");
        fs::write(temp("c").join("claude.ps1"), "").unwrap();
        assert_eq!(find_on(&std::env::join_paths([temp("c")]).unwrap(), ".PS1;.EXE"), None, "only exe and cmd shims run");
    }

    #[test]
    fn the_capture_hook_writes_each_payload_to_its_own_file_through_the_hook_shell_even_with_a_quote_in_the_path() {
        let dir = temp("cap").join("O'Brien $HOME data").join("hooks-1");
        fs::create_dir_all(&dir).unwrap();
        let settings: Value = serde_json::from_str(&capture_settings(&dir, &["mcp__a__x", "mcp__a__y"])).unwrap();
        for event in ["PostToolUse", "PostToolUseFailure"] {
            assert_eq!(settings["hooks"][event][0]["matcher"], "mcp__a__x|mcp__a__y", "{event}");
        }
        let command = settings["hooks"]["PostToolUse"][0]["hooks"][0]["command"].as_str().unwrap();
        // The shell Claude Code runs hooks through: Git Bash on Windows, `sh` elsewhere.
        let bash = if cfg!(windows) { std::env::var("CLAUDE_CODE_GIT_BASH_PATH").unwrap_or(r"C:\Program Files\Git\bin\bash.exe".into()) } else { "sh".into() };
        for payload in [r#"{"n":1}"#, r#"{"n":2}"#] {
            let mut child = Command::new(&bash).args(["-c", command]).stdin(Stdio::piped()).spawn().unwrap();
            child.stdin.take().unwrap().write_all(payload.as_bytes()).unwrap();
            assert!(child.wait().unwrap().success());
        }
        let mut got: Vec<i64> = take_captured(&dir).iter().map(|v| v["n"].as_i64().unwrap()).collect();
        got.sort();
        assert_eq!(got, [1, 2]);
        assert!(!dir.exists(), "payloads are deleted with the run");
    }

    #[test]
    fn startup_sweeps_capture_folders_a_killed_run_left_and_nothing_else() {
        let runs = temp("sweep");
        for d in ["hooks-12-0", "hooks-99-3", "keep"] {
            fs::create_dir_all(runs.join(d)).unwrap();
            fs::write(runs.join(d).join("XXXXabcd"), "{}").unwrap();
        }
        fs::write(runs.join("hooks-file.txt"), "a file, not a capture folder").unwrap();
        sweep_captures(&runs);
        let mut left: Vec<String> = fs::read_dir(&runs).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["hooks-file.txt", "keep"]);
        sweep_captures(&runs.join("missing")); // no runs folder yet: nothing to do
    }

    #[test]
    fn the_sweep_deletes_only_the_runs_project_folder_even_with_just_an_empty_memory_dir() {
        let home = temp("sweepproj");
        let runs = home.join("data").join("runs");
        let projects = home.join(".claude").join("projects");
        fs::create_dir_all(projects.join(project_name(&runs)).join("memory")).unwrap();
        fs::create_dir_all(projects.join("C--Users-someone-else").join("memory")).unwrap();
        sweep_project(&home, &runs);
        assert!(!projects.join(project_name(&runs)).exists());
        assert!(projects.join("C--Users-someone-else").join("memory").exists(), "another project's memory is kept");
        sweep_project(&home.join("nohome"), &runs); // nothing there: nothing to do
    }

    /// The run count is process-wide: tests that hold runs take turns.
    static RUNS: Mutex<()> = Mutex::new(());

    #[test]
    fn the_shared_project_folder_is_kept_while_another_run_is_going() {
        let _turn = RUNS.lock().unwrap_or_else(|e| e.into_inner());
        let d = temp("busy").join("C--d-runs");
        let mk = || fs::create_dir_all(d.join("memory")).unwrap();
        mk();
        let other = InFlight::start();
        assert!(!remove_if_idle(&[d.clone()], 0), "another run is going: background retry skips");
        let mine = InFlight::start();
        assert!(!remove_if_idle(&[d.clone()], 1), "another run besides mine: my run's end skips");
        assert!(d.exists());
        drop(other);
        assert!(remove_if_idle(&[d.clone()], 1), "only mine: deleted");
        assert!(!d.exists());
        drop(mine);
        mk();
        assert!(remove_if_idle(&[d.clone()], 0), "nothing going: the retry deletes");
        assert!(!d.exists());
    }

    #[test]
    fn a_folder_left_while_runs_overlap_is_deleted_by_the_end_that_finds_none_going() {
        let _turn = RUNS.lock().unwrap_or_else(|e| e.into_inner());
        let root = temp("overlap");
        let (a, b) = (root.join("A-left-by-run-1"), root.join("B-of-run-2"));
        [&a, &b].iter().for_each(|d| fs::create_dir_all(d.join("tool-results")).unwrap());
        let (one, two) = (InFlight::start(), InFlight::start());
        assert!(!remove_if_idle(std::slice::from_ref(&a), 1), "run 1 ends while run 2 goes");
        drop(one);
        assert!(a.exists());
        assert!(remove_if_idle(std::slice::from_ref(&b), 1), "run 2 ends alone");
        drop(two);
        assert!(!a.exists() && !b.exists(), "run 2's end deleted run 1's folder too");
    }

    #[test]
    fn the_version_runs_once_for_callers_asking_together_and_a_failed_answer_is_kept_too() {
        for answer in [Some("2.1.319 (Claude Code)"), None] {
            let (cell, runs) = (OnceLock::new(), AtomicUsize::new(0));
            // A slow --version, asked by 8 fetches at once.
            let ask = || {
                runs.fetch_add(1, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(200));
                answer.map(String::from)
            };
            let got = parallel(&[(); 8], 8, |_| once(&cell, ask));
            assert_eq!(got, vec![answer.map(String::from); 8], "{answer:?}");
            assert_eq!(once(&cell, || panic!("asked again")), answer.map(String::from));
            assert_eq!(runs.load(Ordering::SeqCst), 1, "{answer:?}: one run");
        }
    }

    #[test]
    fn parallel_runs_at_most_n_at_once_and_keeps_the_order() {
        let (going, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let items: Vec<u32> = (1..=9).collect();
        let out = parallel(&items, 3, |n| {
            most.fetch_max(going.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(200));
            going.fetch_sub(1, Ordering::SeqCst);
            n * 10
        });
        assert_eq!(out, [10, 20, 30, 40, 50, 60, 70, 80, 90]);
        assert_eq!(most.load(Ordering::SeqCst), 3);
        assert!(parallel(&[] as &[u32], 3, |n| *n).is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn a_hooks_transcript_path_adds_its_project_folder_only_when_directly_under_claude_projects() {
        let home = Path::new(r"C:\h");
        let runs = Path::new(r"C:\d\runs");
        let at = |tp: &str| project_dirs(home, runs, &[json!({ "transcript_path": tp })]);
        let slug_dir = PathBuf::from(r"C:\h\.claude\projects\C--d-runs");
        assert_eq!(at(r"C:\h\.claude\projects\C--d-runs\s.jsonl"), [slug_dir.clone()], "same as the slug");
        assert_eq!(at("c:/H/.claude/projects/Other-Slug/s.jsonl"), [slug_dir.clone(), PathBuf::from(r"C:\h\.claude\projects\Other-Slug")]);
        // Win32 strips trailing dots and spaces, so "...", " ", ". ." and ".. " name projects itself; "C:" is drive-relative.
        for outside in [
            r"C:\h\.claude\projects\..\s.jsonl",
            r"C:\h\.claude\projects\...\s.jsonl",
            r"C:\h\.claude\projects\ \s.jsonl",
            r"C:\h\.claude\projects\. .\s.jsonl",
            r"C:\h\.claude\projects\.. \s.jsonl",
            r"C:\h\.claude\projects\C:\s.jsonl",
            r"C:\h\.claude\projects\abc.\s.jsonl",
            r"C:\h\.claude\projects\s.jsonl",
            r"C:\h\.claude\projects\a\b\s.jsonl",
            r"C:\h\.claude\x\s.jsonl",
            r"C:\elsewhere\s.jsonl",
        ] {
            assert_eq!(at(outside), [slug_dir.clone()], "{outside}");
        }
        assert_eq!(project_dirs(home, runs, &[]), [slug_dir]);
    }

    #[cfg(not(windows))]
    #[test]
    fn a_hooks_transcript_path_adds_its_project_folder_only_when_directly_under_claude_projects() {
        let home = Path::new("/h");
        let runs = Path::new("/d/runs"); // not on disk: its slug is of the path as given
        let at = |tp: &str| project_dirs(home, runs, &[json!({ "transcript_path": tp })]);
        let slug_dir = PathBuf::from("/h/.claude/projects/-d-runs");
        assert_eq!(at("/h/.claude/projects/-d-runs/s.jsonl"), [slug_dir.clone()], "same as the slug");
        assert_eq!(at("/h/.claude/projects/Other-Slug/s.jsonl"), [slug_dir.clone(), PathBuf::from("/h/.claude/projects/Other-Slug")]);
        for outside in [
            "/h/.claude/projects/../s.jsonl",
            "/h/.claude/projects/.../s.jsonl",
            "/h/.claude/projects/ /s.jsonl",
            "/h/.claude/projects/a\\b/s.jsonl",
            "/h/.claude/projects/abc./s.jsonl",
            "/h/.claude/projects/s.jsonl",
            "/h/.claude/projects/a/b/s.jsonl",
            "/h/.claude/x/s.jsonl",
            "/elsewhere/s.jsonl",
        ] {
            assert_eq!(at(outside), [slug_dir.clone()], "{outside}");
        }
        assert_eq!(project_dirs(home, runs, &[]), [slug_dir]);
    }

    #[cfg(not(windows))]
    #[test]
    fn the_project_name_is_the_slug_of_the_resolved_cwd() {
        let real = temp("realcwd");
        let link = temp("linkparent").join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert_eq!(project_name(&link), slug(&fs::canonicalize(&real).unwrap()), "a link resolves as the child's cwd does");
        assert_eq!(project_name(Path::new("/no/such/dir")), "-no-such-dir", "unresolvable: the path as given");
    }

    #[cfg(not(windows))]
    #[test]
    fn off_windows_plain_claude_is_found_only_when_executable() {
        use std::os::unix::fs::PermissionsExt;
        let (a, b) = (temp("unix-a"), temp("unix-b"));
        let path = std::env::join_paths([&a, &b]).unwrap();
        fs::write(a.join("claude"), "").unwrap(); // not executable: skipped
        fs::write(b.join("claude"), "").unwrap();
        fs::set_permissions(b.join("claude"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::create_dir_all(a.join("claude.exe")).unwrap();
        assert_eq!(find_on(&path, ""), Some(b.join("claude")));
        fs::set_permissions(a.join("claude"), fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(find_on(&path, ""), Some(a.join("claude")), "first PATH entry wins");
    }

    #[test]
    fn merged_paths_keep_the_first_of_each_dir_in_order() {
        let p = |s: &[&str]| std::env::join_paths(s).unwrap();
        let merged = merge_paths(&[p(&["/a", "/b"]), p(&["/b", "", "/c"]), "/a".into()]);
        assert_eq!(std::env::split_paths(&merged).collect::<Vec<_>>(), [PathBuf::from("/a"), "/b".into(), "/c".into()]);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_login_shells_path_is_read_past_a_profiles_banner() {
        let dir = temp("loginsh");
        let shell = dir.join("sh");
        // A stand-in shell: refuses anything but an interactive login (`-i -l -c`), prints a banner, then runs the
        // command with a PATH of its own.
        fs::write(&shell, "#!/bin/sh\n[ \"$1 $2 $3\" = '-i -l -c' ] || exit 2\necho 'Welcome <<not this>>'\nshift 2\nPATH=/from/profile:/usr/bin exec /bin/sh \"$@\"\n").unwrap();
        fs::set_permissions(&shell, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        assert_eq!(login_shell_path(&shell.clone().into(), &[], Duration::from_secs(10)), Some("/from/profile:/usr/bin".into()));
        let silent = dir.join("silent");
        fs::write(&silent, "#!/bin/sh\nexit 1\n").unwrap();
        fs::set_permissions(&silent, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        assert_eq!(login_shell_path(&silent.into(), &[], Duration::from_secs(10)), None, "no PATH printed: none");
        assert!(known_dirs(Path::new("/Users/x")).contains(&PathBuf::from("/Users/x/.local/bin")));
    }

    /// The real zsh: a PATH set only in `.zshrc` (where nvm puts it) is found, and one in `.zprofile` too.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_path_set_in_zshrc_or_zprofile_is_found() {
        let zdot = temp("zdotdir");
        fs::write(zdot.join(".zprofile"), "export PATH=\"/from/zprofile:$PATH\"\n").unwrap();
        fs::write(zdot.join(".zshrc"), "echo 'Good morning'\nexport PATH=\"/from/zshrc:$PATH\"\n").unwrap();
        let path = login_shell_path(&"/bin/zsh".into(), &[("ZDOTDIR", zdot.as_os_str())], Duration::from_secs(10)).expect("zsh printed its PATH");
        let dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
        assert!(dirs.contains(&PathBuf::from("/from/zshrc")), "{path:?}");
        assert!(dirs.contains(&PathBuf::from("/from/zprofile")), "{path:?}");
    }
}
