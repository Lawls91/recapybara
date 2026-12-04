use recapybara_lib::{calendar, claude};
use serde_json::Value;
use std::{fs, path::PathBuf};

const FAKE: &str = env!("CARGO_BIN_EXE_fake-claude");

fn temp_dir(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("mc-{name}-{}", std::process::id()))
}

fn temp(name: &str) -> PathBuf {
    let d = temp_dir(name);
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn run_case(name: &str, scenario_json: &str, capture: &'static [&'static str]) -> (PathBuf, std::io::Result<claude::Output>) {
    run_within(name, scenario_json, capture, claude::RUN_TIMEOUT)
}

fn run_within(name: &str, scenario_json: &str, capture: &'static [&'static str], timeout: std::time::Duration) -> (PathBuf, std::io::Result<claude::Output>) {
    let dir = temp(name);
    let scenario = dir.join("scenario.json");
    fs::write(&scenario, scenario_json).unwrap();
    std::env::set_var("FAKE_CLAUDE_SCENARIO", &scenario);
    std::env::set_var("RECAPYBARA_HOME", dir.join("home"));
    std::env::set_var("ANTHROPIC_API_KEY", "sk-should-not-leak");
    // As when the app was started from a Claude Code session.
    std::env::set_var("CLAUDECODE", "1");
    std::env::set_var("CLAUDE_CODE_ENTRYPOINT", "cli");
    std::env::set_var("CLAUDE_CODE_GIT_BASH_PATH", r"C:\Program Files\Git\bin\bash.exe");
    let sibling = dir.join("home").join(".claude").join("projects").join("sibling");
    fs::create_dir_all(&sibling).unwrap();
    // Bigger than a pipe buffer, as a long meeting's transcript is.
    let stdin = format!("on stdin{}", "x".repeat(200_000));
    let run = claude::ClaudeRun { stdin, capture, timeout, ..calendar::run_for(chrono::Utc::now(), &[], false) };
    let out = claude::run(&FAKE.into(), &dir.join("data").join("runs"), &dir.join("home"), &run);
    (dir, out)
}

// One test, so the process-wide env vars above never race.
#[test]
fn run_is_isolated_and_cleans_its_project_folder() {
    let (dir, out) = run_case("runner", r#"{"result":{"is_error":false}}"#, &[]);
    assert_eq!(serde_json::from_str::<Value>(&out.unwrap().stdout).unwrap()["is_error"], false);

    let rec: Value = serde_json::from_str(
        fs::read_to_string(dir.join("scenario.json.record.jsonl")).unwrap().lines().next().unwrap(),
    )
    .unwrap();
    let argv: Vec<&str> = rec["argv"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
    for flag in ["-p", "--permission-mode", "dontAsk", "--setting-sources", "project", "--no-session-persistence", "--output-format", "json", "--model", "haiku"] {
        assert!(argv.contains(&flag), "missing {flag} in {argv:?}");
    }
    assert!(!argv.contains(&"--bare"));
    assert!(rec["env"].get("ANTHROPIC_API_KEY").is_none());
    assert!(rec["env"].get("CLAUDECODE").is_none(), "a nested-session marker");
    assert!(rec["env"].get("CLAUDE_CODE_ENTRYPOINT").is_none());
    assert_eq!(rec["env"]["CLAUDE_CODE_GIT_BASH_PATH"], r"C:\Program Files\Git\bin\bash.exe", "Claude Code on Windows needs it");
    assert_eq!(rec["stdin"].as_str().unwrap().len(), 200_008);
    assert!(!PathBuf::from(rec["projectDir"].as_str().unwrap()).exists(), "runs project folder not deleted");
    assert!(dir.join("home/.claude/projects/sibling").exists(), "sibling deleted");
    fs::remove_dir_all(&dir).unwrap();

    // Each run's metrics go on one line of <data>/runs.jsonl: never its prompt, stdin or reply.
    let result = r#"{"result":{"type":"result","is_error":false,"duration_ms":23400,"duration_api_ms":9900,"num_turns":10,"result":"SYNTHETIC REPLY",
        "total_cost_usd":0.0118,"usage":{"input_tokens":30,"cache_creation_input_tokens":49000,"cache_read_input_tokens":119000,"output_tokens":1540}}}"#;
    let (dir, out) = run_case("runnerlog", result, &[]);
    out.unwrap();
    let (_, failed) = run_within("runnerlog2", r#"{"exitCode":3}"#, &[], claude::RUN_TIMEOUT);
    assert!(failed.is_err());
    let log = fs::read_to_string(dir.join("data").join("runs.jsonl")).unwrap();
    let line: Value = serde_json::from_str(log.trim()).unwrap();
    assert_eq!(line["kind"], "refresh");
    assert_eq!(line["model"], "haiku");
    assert_eq!((line["duration_ms"].as_u64(), line["duration_api_ms"].as_u64(), line["num_turns"].as_u64()), (Some(23400), Some(9900), Some(10)));
    assert_eq!(line["total_cost_usd"], 0.0118);
    assert_eq!(line["usage"]["cache_read_input_tokens"], 119000);
    assert!(line["wall_ms"].as_u64().is_some());
    assert!(!log.contains("SYNTHETIC REPLY") && !log.contains("on stdin") && !log.contains("outlook_calendar_search"), "{log}");
    let failed: Value = serde_json::from_str(fs::read_to_string(temp_dir("runnerlog2").join("data").join("runs.jsonl")).unwrap().trim()).unwrap();
    assert_eq!((failed["kind"].as_str(), failed["duration_ms"].is_null()), (Some("refresh"), true), "a failed run gets its line too");
    assert!(line.get("error").is_none(), "a good run has no error");
    assert!(failed["error"].as_str().is_some_and(|e| e.starts_with("claude exited with")), "and why it failed: {failed}");
    fs::remove_dir_all(&dir).unwrap();

    // Signed out, as Claude Code 2.1.336 answers with no credentials (seen by hand): it fails as signed out, its
    // card and status line say how to sign in, and the run log keeps Claude Code's words.
    let signed_out = r#"{"exitCode":1,"result":{"type":"result","subtype":"success","is_error":true,"num_turns":1,"total_cost_usd":0,
        "api_error":"no_credential","api_error_status":null,"result":"Not logged in · Please run /login"}}"#;
    let (dir, out) = run_case("runnersignedout", signed_out, &[]);
    let e = out.unwrap_err();
    assert!(claude::is_signed_out(&e), "{e}");
    assert_eq!(claude::failure(&e, "Try again"), format!("{}, then Try again.", claude::SIGNED_OUT));
    let line: Value = serde_json::from_str(fs::read_to_string(dir.join("data").join("runs.jsonl")).unwrap().trim()).unwrap();
    assert_eq!((line["is_error"].as_bool(), line["error"].as_str()), (Some(true), Some("Not logged in · Please run /login")));
    fs::remove_dir_all(&dir).unwrap();
    // ponytail: an expired sign-in is assumed to answer 401 (not yet seen by hand); the run log's error will show it.
    let expired = r#"{"exitCode":1,"result":{"is_error":true,"api_error_status":401,"result":"OAuth token has expired."}}"#;
    let (dir, out) = run_case("runnerexpired", expired, &[]);
    assert!(claude::is_signed_out(&out.unwrap_err()));
    fs::remove_dir_all(&dir).unwrap();
    // The markers alone count, with no text and even exit 0.
    let (dir, out) = run_case("runnerbare", r#"{"result":{"is_error":true,"api_error_status":401}}"#, &[]);
    assert!(claude::is_signed_out(&out.unwrap_err()));
    fs::remove_dir_all(&dir).unwrap();
    // Any other error result is a plain failure, its words kept; a spawn refused for access is never "signed out".
    let (dir, out) = run_case("runnerother", r#"{"exitCode":1,"result":{"is_error":true,"result":"API Error: 529 Overloaded"}}"#, &[]);
    let e = out.unwrap_err();
    assert!(!claude::is_signed_out(&e) && e.to_string().ends_with("API Error: 529 Overloaded"), "{e}");
    assert!(!claude::is_signed_out(&std::io::ErrorKind::PermissionDenied.into()));
    fs::remove_dir_all(&dir).unwrap();

    // A failing run is an error, and still cleans up.
    let (dir, out) = run_case("runnerfail", r#"{"exitCode":3}"#, &[]);
    assert!(out.is_err());
    let rec: Value = serde_json::from_str(
        fs::read_to_string(dir.join("scenario.json.record.jsonl")).unwrap().lines().next().unwrap(),
    )
    .unwrap();
    assert!(!PathBuf::from(rec["projectDir"].as_str().unwrap()).exists());
    fs::remove_dir_all(&dir).unwrap();

    // A capture run: each hook payload reaches the app raw, a tool outside the capture list doesn't,
    // and nothing of it is left in the runs folder.
    let scenario = serde_json::json!({ "result": { "is_error": false }, "hooks": [
        { "tool_name": "mcp__x__a", "tool_input": { "n": 1 }, "tool_response": [{ "type": "text", "text": "first" }] },
        { "event": "PostToolUseFailure", "tool_name": "mcp__x__b", "tool_input": { "n": 2 }, "error": "boom" },
        { "tool_name": "mcp__x__other", "tool_input": { "n": 3 }, "tool_response": "not captured" }
    ]});
    let (dir, out) = run_case("runnerhook", &scenario.to_string(), &["mcp__x__a", "mcp__x__b"]);
    let mut got: Vec<(String, i64)> = out
        .unwrap()
        .captured
        .iter()
        .map(|p| (p["hook_event_name"].as_str().unwrap().to_string(), p["tool_input"]["n"].as_i64().unwrap()))
        .collect();
    got.sort();
    assert_eq!(got, [("PostToolUse".to_string(), 1), ("PostToolUseFailure".to_string(), 2)]);
    let runs = dir.join("data").join("runs");
    assert_eq!(fs::read_dir(&runs).unwrap().count(), 0, "payload files left in {}", runs.display());
    fs::remove_dir_all(&dir).unwrap();

    // A hung run is stopped at its timeout and fails, and so is a hung --version; a prompt one still answers.
    let short = std::time::Duration::from_millis(1500);
    let started = std::time::Instant::now();
    let (dir, out) = run_within("runnerhung", r#"{"result":{"is_error":false},"delayMs":20000}"#, &[], short);
    assert_eq!(out.unwrap_err().kind(), std::io::ErrorKind::TimedOut);
    assert!(started.elapsed() < std::time::Duration::from_secs(8), "stopped at the timeout, not at the run's end: {:?}", started.elapsed());
    fs::write(dir.join("scenario.json"), r#"{"version":"2.1.318 (Claude Code)","versionDelayMs":20000}"#).unwrap();
    let started = std::time::Instant::now();
    assert_eq!(claude::version_within(&FAKE.into(), short), None);
    assert!(started.elapsed() < std::time::Duration::from_secs(8));
    fs::write(dir.join("scenario.json"), r#"{"version":"2.1.318 (Claude Code)"}"#).unwrap();
    assert_eq!(claude::version_within(&FAKE.into(), short).as_deref(), Some("2.1.318 (Claude Code)"));
    let _ = fs::remove_dir_all(&dir);
}
