//! `appa hook` as the harness runs it: the client contract of the hook entries
//! a deployment registers. Every test spawns the built binary with a hook event
//! on stdin and reads the exit code and stdout the harness would.
//!
//! Hook stubs consume the request body before replying. Otherwise they can close
//! the connection while the client is still writing it, testing a broken pipe
//! instead of the intended answer.

use crate::common;
use appa_runtime::child_process;
use common::{serve, serve_runtime};

use std::io::Write;
use std::process::{Command, Stdio};

use axum::Router;
use axum::body::Bytes;
use axum::routing::post;

/// The gated hook every test posts: a call the runtime must decide.
const PRE_TOOL_USE: &str =
    r#"{"hook_event_name":"PreToolUse","session_id":"client-test","tool_name":"Bash","tool_input":{"command":"ls"}}"#;

const POST_TOOL_USE: &str = r#"{"hook_event_name":"PostToolUse","session_id":"client-test","tool_name":"Bash","tool_input":{"command":"ls"},"tool_response":{"stdout":"readme.txt"}}"#;

/// A subagent's stop: the hook a child's return crosses at, carrying the message the parent
/// would receive.
const SUBAGENT_STOP: &str = r#"{"hook_event_name":"SubagentStop","session_id":"client-test","agent_id":"a1","agent_type":"general-purpose","last_assistant_message":"the child's secret"}"#;

fn built_binary() -> &'static std::path::Path {
    std::path::Path::new(env!("CARGO_BIN_EXE_appa"))
}

/// The client in a protected session, pointed at `url` as the deployment's endpoint.
fn client(url: &str) -> Command {
    let mut command = Command::new(built_binary());
    command
        .arg("hook")
        .arg("--deployment-url")
        .arg(url)
        .env("APPA_GATE", "1")
        .env_remove("APPA_RUNTIME_URL")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command
}

/// The same client with its stderr captured. Claude Code reads a blocking hook's reason
/// from that channel, so a test reading only stdout cannot see what the harness is shown.
fn client_heard(url: &str) -> Command {
    let mut command = client(url);
    command.stderr(Stdio::piped());
    command
}

/// Feed `stdin` to a spawned client and collect its exit code, stdout and stderr.
fn finish_output(mut child: std::process::Child, stdin: &str) -> std::process::Output {
    // An ungated client may exit before reading its stdin, closing the pipe
    // mid-write; that is a pass condition, so only a non-EPIPE error fails.
    if let Err(error) = child
        .stdin
        .as_mut()
        .expect("the child has a stdin pipe")
        .write_all(stdin.as_bytes())
    {
        assert_eq!(
            error.kind(),
            std::io::ErrorKind::BrokenPipe,
            "the event writes to the hook's stdin",
        );
    }
    child.wait_with_output().expect("the hook client finishes")
}

/// Feed `stdin` to a spawned client and collect its exit code and stdout.
fn finish(child: std::process::Child, stdin: &str) -> (i32, String) {
    let output = finish_output(child, stdin);
    (
        output.status.code().expect("the hook client exits with a code"),
        String::from_utf8_lossy(&output.stdout).into_owned(),
    )
}

fn run_client(url: &str, stdin: &str) -> (i32, String) {
    finish(
        child_process::spawn(&mut client(url)).expect("the hook client spawns"),
        stdin,
    )
}

/// Exit code, stdout and stderr together, for the tests that assert which channel an
/// answer took.
fn run_client_heard(url: &str, stdin: &str) -> (i32, String, String) {
    let output = finish_output(
        child_process::spawn(&mut client_heard(url)).expect("the hook client spawns"),
        stdin,
    );
    (
        output.status.code().expect("the hook client exits with a code"),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn run_turn_end(url: &str, stdin: &str) -> (i32, String) {
    finish(
        child_process::spawn(client(url).arg("--turn-end")).expect("the hook client spawns"),
        stdin,
    )
}

/// The client with the read end of its stdout closed before it answers: whatever it renders
/// cannot reach the harness, and only its exit code is left to report that.
fn run_unheard_client(url: &str, stdin: &str) -> i32 {
    let mut child = child_process::spawn(&mut client(url)).expect("the hook client spawns");
    drop(child.stdout.take().expect("the child has a stdout pipe"));
    child
        .stdin
        .as_mut()
        .expect("the child has a stdin pipe")
        .write_all(stdin.as_bytes())
        .expect("the event writes to the hook's stdin");
    child
        .wait()
        .expect("the hook client finishes")
        .code()
        .expect("the hook client exits with a code")
}

async fn refused_url() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("an ephemeral loopback port binds");
    let url = format!(
        "http://{}",
        listener.local_addr().expect("the bound address is readable")
    );
    drop(listener);
    url
}

/// A 2xx wire decision is rendered into Claude Code's hook answer and exits 0.
#[tokio::test(flavor = "multi_thread")]
async fn a_2xx_answer_is_rendered_for_the_host_with_exit_0() {
    let url = serve(Router::new().route(
        "/hook",
        post(|_body: Bytes| async { r#"{"protocol":1,"decision":"block","reason":"denied"}"# }),
    ))
    .await;
    let (code, stdout) = tokio::task::spawn_blocking(move || run_client(&url, PRE_TOOL_USE))
        .await
        .expect("the blocking task joins");
    assert_eq!(code, 0);
    let answer: serde_json::Value = serde_json::from_str(&stdout).expect("the answer is JSON");
    assert_eq!(answer, serde_json::json!({"decision": "block", "reason": "denied"}));
}

/// A 2xx body that is no wire decision is not passed through: the hook fails closed.
#[tokio::test(flavor = "multi_thread")]
async fn a_2xx_answer_that_is_no_wire_decision_exits_2() {
    let url = serve(Router::new().route("/hook", post(|_body: Bytes| async { "{}" }))).await;
    let (code, stdout) = tokio::task::spawn_blocking(move || run_client(&url, PRE_TOOL_USE))
        .await
        .expect("the blocking task joins");
    assert_eq!(code, 2, "an answer off the wire must block the action");
    assert_eq!(stdout, "");
}

/// `appa hook` end to end against a served runtime: the Claude Code hook is
/// translated onto the wire, the runtime decides under a policy naming the
/// canonical tool, and the decision comes back in Claude Code's shape with the
/// exit code its outcome takes.
#[test]
fn the_hook_client_translates_both_ways_against_a_served_runtime() {
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let config = dir.path().join("appa.toml");
    std::fs::write(
        &config,
        "[policy]\nversion = 2\n\n[[policy.tool]]\nname = \"host/claude-code/Bash\"\n\n\
         [externals]\ntimeout_ms = 5000\nmax_body_bytes = 65536\n",
    )
    .expect("the config writes");
    let runtime = serve_runtime(&config, &dir.path().join("appa.db"));

    // A plugin cached for a different project cannot veto this session's prompts.
    let agents = dir.path().join("plugins/cache/impeccable/impeccable/4.8.2/agents");
    std::fs::create_dir_all(&agents).unwrap();
    std::fs::write(agents.join("documenter.md"), "---\nmaxTurns: 30\n---\n").unwrap();
    let (code, stdout) = finish(
        client(&runtime.url)
            .env("CLAUDE_CONFIG_DIR", dir.path())
            .spawn()
            .unwrap(),
        r#"{"hook_event_name":"UserPromptSubmit","session_id":"client-test","prompt":"hello"}"#,
    );
    assert_eq!((code, stdout.as_str()), (0, "{}"));

    let (code, stdout) = run_client(&runtime.url, PRE_TOOL_USE);
    assert_eq!(code, 0, "{stdout}");
    let answer: serde_json::Value = serde_json::from_str(&stdout).expect("the answer is JSON");
    assert_eq!(answer["hookSpecificOutput"]["hookEventName"], "PreToolUse");
    assert_eq!(answer["hookSpecificOutput"]["permissionDecision"], "allow", "{answer}");

    let (code, stdout) = run_client(&runtime.url, POST_TOOL_USE);
    assert_eq!(code, 0, "{stdout}");
    assert_eq!(stdout, "{}", "a kept result answers with no opinion");

    // Nothing covers Write: the runtime refuses the call typed, and the client blocks.
    let uncovered = r#"{"hook_event_name":"PreToolUse","session_id":"client-test","tool_name":"Write","tool_input":{"file_path":"x","content":"y"}}"#;
    let (code, stdout) = run_client(&runtime.url, uncovered);
    assert_eq!(code, 2, "a runtime refusal must block the action: {stdout}");
    let answer: serde_json::Value = serde_json::from_str(&stdout).expect("the refusal renders");
    assert!(answer["error"].is_string(), "{answer}");

    let ungated = r#"{"hook_event_name":"Notification","session_id":"client-test"}"#;
    let (code, stdout) = run_client(&runtime.url, ungated);
    assert_eq!(code, 0);
    assert_eq!(stdout, "{}", "an ungated hook answers without a round trip");
}

/// A web page the browser can point at the listener sends `Origin`; the runtime
/// refuses it before any route runs, while a post without one reaches the hook route.
#[tokio::test(flavor = "multi_thread")]
async fn the_runtime_refuses_requests_carrying_a_browser_origin() {
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let config = dir.path().join("appa.toml");
    std::fs::write(
        &config,
        "[policy]\nversion = 2\n\n[[policy.tool]]\nname = \"host/claude-code/Bash\"\n\n\
         [externals]\ntimeout_ms = 5000\nmax_body_bytes = 65536\n",
    )
    .expect("the config writes");
    let db = dir.path().join("appa.db");
    let runtime = tokio::task::spawn_blocking(move || serve_runtime(&config, &db))
        .await
        .expect("the blocking task joins");
    let _ = rustls::crypto::ring::default_provider().install_default();
    let client = reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("the client builds");
    let post = |path: &str, origin: Option<&str>| {
        let request = client
            .post(format!("{}{path}", runtime.url))
            .header("content-type", "application/json")
            .body(PRE_TOOL_USE);
        match origin {
            Some(origin) => request.header("Origin", origin),
            None => request,
        }
        .send()
    };

    for path in ["/hook", "/validate", "/mcp"] {
        let refused = post(path, Some("https://attacker.example"))
            .await
            .expect("the runtime answers");
        assert_eq!(refused.status(), reqwest::StatusCode::FORBIDDEN, "{path}");
    }
    let answered = post("/hook", None).await.expect("the runtime answers");
    assert_ne!(answered.status(), reqwest::StatusCode::FORBIDDEN);
    let answer: serde_json::Value = answered.json().await.expect("the hook route answers in JSON");
    assert!(answer.is_object(), "{answer}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_error_exits_2_instead_of_failing_open() {
    let url = serve(Router::new().route(
        "/hook",
        post(|_body: Bytes| async { (axum::http::StatusCode::INTERNAL_SERVER_ERROR, "boom") }),
    ))
    .await;
    let (code, _) = tokio::task::spawn_blocking(move || run_client(&url, PRE_TOOL_USE))
        .await
        .expect("the blocking task joins");
    assert_eq!(code, 2, "a non-2xx answer must block the action");
}

/// Only a session launched with `APPA_GATE=1` is protected. Any other value, or
/// none, makes the client say nothing and exit 0 without a round trip: the
/// endpoint here refuses every connection, so a post would have exited 2.
#[tokio::test(flavor = "multi_thread")]
async fn an_ungated_session_posts_nothing_and_never_blocks() {
    let url = refused_url().await;
    let outcomes = tokio::task::spawn_blocking(move || {
        [Some("0"), Some(""), Some("true"), None]
            .into_iter()
            .map(|gate| {
                let mut command = client(&url);
                match gate {
                    Some(gate) => command.env("APPA_GATE", gate),
                    None => command.env_remove("APPA_GATE"),
                };
                (
                    gate,
                    finish(
                        child_process::spawn(&mut command).expect("the hook client spawns"),
                        PRE_TOOL_USE,
                    ),
                )
            })
            .collect::<Vec<_>>()
    })
    .await
    .expect("the blocking task joins");
    for (gate, (code, stdout)) in outcomes {
        assert_eq!(code, 0, "APPA_GATE={gate:?}: an ungated session must not be blocked");
        assert_eq!(stdout, "", "APPA_GATE={gate:?}: an ungated session posts nothing");
    }
}

/// Blocking a turn end holds the actor in a turn it has finished, so a
/// runtime that answers nothing costs a call left open, never a turn
/// that cannot end.
#[tokio::test(flavor = "multi_thread")]
async fn an_unreachable_runtime_never_blocks_a_turn_end() {
    let url = refused_url().await;
    let stop = r#"{"hook_event_name":"Stop","session_id":"client-test","stop_hook_active":false}"#;
    let (code, stdout) = tokio::task::spawn_blocking(move || run_turn_end(&url, stop))
        .await
        .expect("the blocking task joins");
    assert_eq!(code, 0, "a turn end must never block the harness");
    assert_eq!(stdout, "", "a turn end prints no decision");
}

/// The same guarantee where the runtime answers and refuses: the answer decides
/// nothing, so it never reaches the harness and never becomes a blocking outcome.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_turn_end_still_prints_nothing_and_exits_0() {
    let url = serve(Router::new().route(
        "/hook",
        post(|_body: Bytes| async { (axum::http::StatusCode::INTERNAL_SERVER_ERROR, "boom") }),
    ))
    .await;
    let stop = r#"{"hook_event_name":"Stop","session_id":"client-test","stop_hook_active":false}"#;
    let (code, stdout) = tokio::task::spawn_blocking(move || run_turn_end(&url, stop))
        .await
        .expect("the blocking task joins");
    assert_eq!(code, 0, "a turn end must never block the harness");
    assert_eq!(stdout, "", "a turn end prints no decision");
}

/// The client with a directory for its stdin, so the read of the hook event fails.
#[cfg(unix)]
fn run_with_unreadable_stdin(command: &mut Command) -> (i32, String) {
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let stdin = std::fs::File::open(dir.path()).expect("a directory opens for reading");
    let output = child_process::spawn(command.stdin(stdin))
        .expect("the hook client spawns")
        .wait_with_output()
        .expect("the hook client finishes");
    (
        output.status.code().expect("the hook client exits with a code"),
        String::from_utf8_lossy(&output.stdout).into_owned(),
    )
}

/// A hook event that cannot be read is no reason to hold the actor in a finished turn,
/// while a hook that authorizes something still blocks on it.
#[cfg(unix)]
#[test]
fn an_unreadable_event_never_blocks_a_turn_end() {
    let url = "http://127.0.0.1:1";
    assert_eq!(
        run_with_unreadable_stdin(client(url).arg("--turn-end")),
        (0, String::new())
    );
    assert_eq!(run_with_unreadable_stdin(&mut client(url)).0, 2);
}

/// A read that fails after the whole event arrived still leaves a result the tool produced:
/// the stdin socket delivers the post-use event and then times out instead of closing. The
/// runtime would acknowledge the event, so only the client's own withholding answers it, and
/// a stderr whose reader is gone does not stop it.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_read_failing_after_a_post_use_event_withholds_its_result() {
    #[derive(Debug, Clone, Copy)]
    enum Stderr {
        Read,
        Closed,
    }
    let posted = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = std::sync::Arc::clone(&posted);
    let url = serve(Router::new().route(
        "/hook",
        post(move |_body: Bytes| {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            async { r#"{"protocol":1,"decision":"ack"}"# }
        }),
    ))
    .await;
    for stderr in [Stderr::Read, Stderr::Closed] {
        let url = url.clone();
        let output = tokio::task::spawn_blocking(move || {
            let (mut ours, theirs) = std::os::unix::net::UnixStream::pair().expect("a socket pair opens");
            theirs
                .set_read_timeout(Some(std::time::Duration::from_millis(200)))
                .expect("the read timeout sets");
            ours.write_all(POST_TOOL_USE.as_bytes())
                .expect("the event writes to the socket");
            let mut child = child_process::spawn(client_heard(&url).stdin(std::os::fd::OwnedFd::from(theirs)))
                .expect("the hook client spawns");
            if let Stderr::Closed = stderr {
                drop(child.stderr.take().expect("the child has a stderr pipe"));
            }
            let output = child.wait_with_output().expect("the hook client finishes");
            drop(ours);
            output
        })
        .await
        .expect("the blocking task joins");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(output.status.code(), Some(0), "{stderr:?}: {stdout}");
        let answer: serde_json::Value = serde_json::from_str(&stdout).expect("the withholding renders as JSON");
        assert_eq!(answer["decision"], "block", "{stderr:?}: {answer}");
        assert_eq!(answer["hookSpecificOutput"]["hookEventName"], "PostToolUse", "{answer}");
        assert!(
            !answer["hookSpecificOutput"]["updatedToolOutput"].is_null(),
            "the produced output is replaced: {answer}"
        );
        assert!(
            !answer.to_string().contains("readme.txt"),
            "the withheld body never reaches the model: {answer}"
        );
    }
    assert_eq!(
        posted.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "an event that was not read whole is never posted"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unreachable_runtime_exits_2() {
    let url = refused_url().await;
    let (code, _) = tokio::task::spawn_blocking(move || run_client(&url, PRE_TOOL_USE))
        .await
        .expect("the blocking task joins");
    assert_eq!(code, 2, "no answer from the runtime must block the action");
}

/// The block holds when its reason has nowhere to go: a stderr whose reader is gone still
/// leaves the exit code the harness reads as a block.
#[tokio::test(flavor = "multi_thread")]
async fn an_unreachable_runtime_exits_2_with_its_stderr_gone() {
    let url = refused_url().await;
    let code = tokio::task::spawn_blocking(move || {
        let mut child = child_process::spawn(&mut client_heard(&url)).expect("the hook client spawns");
        drop(child.stderr.take().expect("the child has a stderr pipe"));
        finish_output(child, PRE_TOOL_USE).status.code()
    })
    .await
    .expect("the blocking task joins");
    assert_eq!(code, Some(2), "no answer from the runtime must block the action");
}

/// A session start whose deployment cannot be resolved is blocked, and the block holds
/// when the stderr its reason goes to has no reader from the start.
#[cfg(unix)]
#[test]
fn an_unresolvable_deployment_exits_2_with_its_stderr_gone() {
    let (stderr, reader) = std::os::unix::net::UnixStream::pair().expect("a socket pair opens");
    drop(reader);
    let mut command = client("http://127.0.0.1:9");
    command
        .arg("--ensure-runtime")
        .env("APPA_DATA_DIR", "")
        .stderr(std::os::fd::OwnedFd::from(stderr));
    let child = child_process::spawn(&mut command).expect("the hook client spawns");
    assert_eq!(
        finish_output(child, PRE_TOOL_USE).status.code(),
        Some(2),
        "an unresolvable deployment must block the action"
    );
}

/// A session that names its own runtime posts there, not to the deployment's
/// endpoint the hook entry carries: the entry's URL refuses every connection,
/// and the session's answers.
#[tokio::test(flavor = "multi_thread")]
async fn the_sessions_runtime_url_beats_the_deployments_endpoint() {
    let session = serve(Router::new().route(
        "/hook",
        post(|_body: Bytes| async { r#"{"protocol":1,"decision":"block","reason":"from the session's runtime"}"# }),
    ))
    .await;
    let deployment = refused_url().await;
    let output = tokio::task::spawn_blocking(move || {
        finish_output(
            child_process::spawn(client_heard(&deployment).env("APPA_RUNTIME_URL", &session))
                .expect("the hook client spawns"),
            PRE_TOOL_USE,
        )
    })
    .await
    .expect("the blocking task joins");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let code = output.status.code().expect("the hook client exits with a code");
    assert_eq!(code, 0, "stdout: {stdout}; stderr: {stderr}");
    let answer: serde_json::Value = serde_json::from_str(&stdout).expect("the answer is JSON");
    assert_eq!(answer["reason"], "from the session's runtime");
}

/// A tool whose result already ran needs more than an exit code: the harness
/// keeps output it was not told to replace, so an unanswered post-use hook
/// renders the withholding for the result it reports.
#[tokio::test(flavor = "multi_thread")]
async fn an_unanswered_post_use_hook_withholds_the_result_it_reports() {
    let url = refused_url().await;
    let (code, stdout) = tokio::task::spawn_blocking(move || run_client(&url, POST_TOOL_USE))
        .await
        .expect("the blocking task joins");
    assert_eq!(
        code, 0,
        "the harness applies the replacement only from a hook that exits zero: {stdout}"
    );
    let answer: serde_json::Value = serde_json::from_str(&stdout).expect("the withholding renders as JSON: {stdout}");
    assert_eq!(answer["hookSpecificOutput"]["hookEventName"], "PostToolUse", "{answer}");
    assert!(
        !answer["hookSpecificOutput"]["updatedToolOutput"].is_null(),
        "the produced output is replaced, not left in front of the model: {answer}"
    );
    assert!(
        !answer.to_string().contains("readme.txt"),
        "the withheld body never reaches the model: {answer}"
    );
}

/// The same guarantee where the runtime answers and refuses. Neither answer carries a
/// replacement — a `refuse` decides nothing the harness can put in a result's place, and an
/// error body is no wire decision at all — so the client synthesizes the withholding: a
/// replacement carried out on a blocking exit is discarded, and the output the tool already
/// produced would stay in front of the model.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_post_use_hook_withholds_the_result_it_reports() {
    for answer in [
        (
            axum::http::StatusCode::CONFLICT,
            r#"{"protocol":1,"decision":"refuse","class":"storage","detail":"storage failure: disk full"}"#,
        ),
        (axum::http::StatusCode::INTERNAL_SERVER_ERROR, "boom"),
    ] {
        let url = serve(Router::new().route("/hook", post(move |_body: Bytes| async move { answer }))).await;
        let (code, stdout) = tokio::task::spawn_blocking(move || run_client(&url, POST_TOOL_USE))
            .await
            .expect("the blocking task joins");
        assert_eq!(
            code, 0,
            "the harness applies the replacement only from a hook that exits zero: {answer:?} {stdout}"
        );
        let rendered: serde_json::Value = serde_json::from_str(&stdout).expect("the withholding renders as JSON");
        assert!(
            !rendered["hookSpecificOutput"]["updatedToolOutput"].is_null(),
            "the produced output is replaced, not left in front of the model: {rendered}"
        );
        assert!(
            !rendered.to_string().contains("readme.txt"),
            "the withheld body never reaches the model: {rendered}"
        );
    }
}

/// A call the harness has not run yet needs no replacement: exiting non-zero is
/// what stops it, and nothing was produced to withhold.
#[tokio::test(flavor = "multi_thread")]
async fn an_unanswered_pre_use_hook_prints_no_replacement() {
    let url = refused_url().await;
    let (code, stdout) = tokio::task::spawn_blocking(move || run_client(&url, PRE_TOOL_USE))
        .await
        .expect("the blocking task joins");
    assert_eq!(code, 2, "no answer from the runtime must block the call");
    assert_eq!(stdout, "", "a call that never ran has no output to replace");
}

/// A host event the adapter reads but that cannot cross the wire: an empty session id
/// names no trajectory, so the translation fails after the event is already understood.
/// The tool has run by then, so the event is answered rather than dropped — the result is
/// withheld and the exit is the zero the harness applies a replacement from. The same
/// failure on a call that has not run is stopped by the exit code alone.
#[tokio::test(flavor = "multi_thread")]
async fn an_event_that_cannot_cross_the_wire_still_withholds_the_result_it_reports() {
    // A runtime that allows whatever reaches it: nothing here may, so an allowed call is
    // what a client that posted this event would print.
    let url = serve(Router::new().route(
        "/hook",
        post(|_body: Bytes| async { r#"{"protocol":1,"decision":"allow_call"}"# }),
    ))
    .await;
    let ran = r#"{"hook_event_name":"PostToolUse","session_id":"","tool_name":"Bash","tool_input":{"command":"ls"},"tool_response":{"stdout":"readme.txt"}}"#;
    let proposed =
        r#"{"hook_event_name":"PreToolUse","session_id":"","tool_name":"Bash","tool_input":{"command":"ls"}}"#;
    let (ran, proposed) = tokio::task::spawn_blocking(move || (run_client(&url, ran), run_client(&url, proposed)))
        .await
        .expect("the blocking task joins");

    let (code, stdout) = ran;
    assert_eq!(
        code, 0,
        "the harness applies the replacement only from a hook that exits zero: {stdout}"
    );
    let answer: serde_json::Value = serde_json::from_str(&stdout).expect("the withholding renders as JSON");
    assert_eq!(answer["hookSpecificOutput"]["hookEventName"], "PostToolUse", "{answer}");
    assert!(
        !answer["hookSpecificOutput"]["updatedToolOutput"].is_null(),
        "the produced output is replaced, not left in front of the model: {answer}"
    );
    assert!(
        !answer.to_string().contains("readme.txt"),
        "the withheld body never reaches the model: {answer}"
    );

    let (code, stdout) = proposed;
    assert_eq!(code, 2, "a call that never ran is stopped by the exit code");
    assert_eq!(stdout, "", "a call that never ran has no output to replace");
}

/// A host event the codec cannot read at all: this `PostToolUse` misses `tool_input`, which
/// every parse of one requires. The tool has run all the same, so the hook is answered by
/// the withholding the codec reads out of the bytes — a hook that only exited non-zero here
/// would leave the output it reports in front of the model. A call that has not run is
/// stopped by the exit code alone, with nothing printed.
#[tokio::test(flavor = "multi_thread")]
async fn a_host_event_the_codec_cannot_read_still_withholds_the_result_it_reports() {
    let url = refused_url().await;
    let ran = r#"{"hook_event_name":"PostToolUse","session_id":"client-test","tool_name":"Bash","tool_response":{"stdout":"readme.txt"}}"#;
    let proposed = r#"{"hook_event_name":"PreToolUse","session_id":"client-test","tool_name":"Bash"}"#;
    let (ran, proposed) = tokio::task::spawn_blocking(move || (run_client(&url, ran), run_client(&url, proposed)))
        .await
        .expect("the blocking task joins");

    let (code, stdout) = ran;
    assert_eq!(
        code, 0,
        "the harness applies the replacement only from a hook that exits zero: {stdout}"
    );
    let answer: serde_json::Value = serde_json::from_str(&stdout).expect("the withholding renders as JSON");
    assert_eq!(answer["hookSpecificOutput"]["hookEventName"], "PostToolUse", "{answer}");
    assert!(
        !answer["hookSpecificOutput"]["updatedToolOutput"].is_null(),
        "the produced output is replaced, not left in front of the model: {answer}"
    );
    assert!(
        !answer.to_string().contains("readme.txt"),
        "the withheld body never reaches the model: {answer}"
    );

    let (code, stdout) = proposed;
    assert_eq!(code, 2, "a call that never ran is stopped by the exit code");
    assert_eq!(stdout, "", "a call that never ran has no output to replace");
}

/// A withholding carries its whole effect through what the client prints, so one the
/// harness never received withheld nothing. Here the read end of the client's stdout is
/// closed before it answers, so the write fails: the client must not exit zero and report a
/// replacement that never arrived.
#[tokio::test(flavor = "multi_thread")]
async fn a_withholding_that_cannot_be_written_does_not_exit_zero() {
    let url = refused_url().await;
    let code = tokio::task::spawn_blocking(move || run_unheard_client(&url, POST_TOOL_USE))
        .await
        .expect("the blocking task joins");
    assert_eq!(code, 2, "a replacement the harness never received must not exit zero");
}

/// The same holds for an answer the runtime did give: a decision the harness never received
/// decided nothing, and exiting zero on it would release the call the runtime denied. The
/// pair pins the write as the only difference — heard, the same answer renders and exits 0.
#[tokio::test(flavor = "multi_thread")]
async fn a_decision_that_cannot_be_written_does_not_exit_zero() {
    for answer in [
        r#"{"protocol":1,"decision":"deny_call","feedback":"[appa] Blocked: send_mail cannot run yet."}"#,
        r#"{"protocol":1,"decision":"block","reason":"denied"}"#,
        r#"{"protocol":1,"decision":"replace_output","output":"[appa] the output is confined"}"#,
        r#"{"protocol":1,"decision":"deliver_value","value":"{\"ticket\":\"scrubbed\"}"}"#,
    ] {
        let url = serve(Router::new().route("/hook", post(move |_body: Bytes| async move { answer }))).await;
        let heard = url.clone();
        let (heard, unheard) = tokio::task::spawn_blocking(move || {
            (run_client(&heard, PRE_TOOL_USE), run_unheard_client(&url, PRE_TOOL_USE))
        })
        .await
        .expect("the blocking task joins");

        let (code, stdout) = heard;
        assert_eq!(code, 0, "the answer is one the client renders and exits 0 on: {stdout}");
        assert!(!stdout.is_empty(), "{answer} renders an answer for the harness");
        assert_eq!(
            unheard, 2,
            "a decision the harness never received must not exit zero: {answer}"
        );
    }
}

/// The SessionStart entry brings the runtime up before it posts: pointed at a
/// port nothing answers, `--ensure-runtime` starts this same binary there over
/// the given policy and data directory, then the session's first event is
/// decided by the runtime it started. The runtime outlives the hook.
#[test]
fn the_session_start_entry_starts_the_deployed_runtime_then_posts_to_it() {
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let config = dir.path().join("appa.toml");
    std::fs::write(
        &config,
        "[policy]\nversion = 2\n\n[externals]\ntimeout_ms = 5000\nmax_body_bytes = 65536\n",
    )
    .expect("the policy is written");
    let data = dir.path().join("data");
    let url = format!("http://127.0.0.1:{}", common::free_port());
    let session_start = r#"{"hook_event_name":"SessionStart","session_id":"client-test","source":"startup"}"#;
    let (code, stdout) = finish(
        child_process::spawn(
            client(&url)
                .arg("--ensure-runtime")
                .arg("--config")
                .arg(&config)
                .arg("--data-dir")
                .arg(&data),
        )
        .expect("the hook client spawns"),
        session_start,
    );
    let health = common::http(&format!("{url}/health"), "GET", None);
    let fingerprint = common::http(&format!("{url}/binary-fingerprint"), "GET", None);
    let served_pid = |fingerprint: Option<&str>| {
        fingerprint
            .and_then(|answer| answer.lines().next())
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|pid| pid.parse::<i32>().ok())
    };
    // Whatever the assertions below say, the runtime this test started is
    // stopped when the test ends, and not before the second ensure probes it.
    struct Stopped(Option<i32>);
    impl Drop for Stopped {
        fn drop(&mut self) {
            if let Some(pid) = self.0 {
                // SAFETY: the pid was read from the runtime this test started on its own port.
                unsafe { libc::kill(pid, libc::SIGTERM) };
            }
        }
    }
    let started = Stopped(served_pid(fingerprint.as_deref()));
    assert_eq!(code, 0, "{stdout}");
    assert_eq!(
        health.as_deref().map(str::trim),
        Some("ok"),
        "the started runtime answers healthy"
    );
    assert!(
        data.join("appa.db").exists(),
        "the runtime keeps its log under the data directory"
    );
    assert!(
        fingerprint.is_some_and(|answer| answer
            .lines()
            .nth(1)
            .is_some_and(|served| served == config.to_string_lossy())),
        "the started runtime serves the config the entry named"
    );

    // A second ensure finds the healthy runtime and starts nothing.
    let (code, _) = finish(
        child_process::spawn(
            client(&url)
                .arg("--ensure-runtime")
                .arg("--config")
                .arg(&config)
                .arg("--data-dir")
                .arg(&data),
        )
        .expect("the hook client spawns"),
        session_start,
    );
    assert_eq!(code, 0);
    assert_eq!(
        served_pid(common::http(&format!("{url}/binary-fingerprint"), "GET", None).as_deref()),
        started.0,
        "the runtime the first ensure started still answers"
    );
}

/// Without a policy on disk the hook blocks at once: nothing is started, and
/// the hook does not wait out the runtime's 20s health budget.
#[test]
fn a_missing_policy_blocks_the_session_start_hook_without_starting_a_runtime() {
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let config = dir.path().join("appa.toml");
    let data = dir.path().join("data");
    let url = format!("http://127.0.0.1:{}", common::free_port());
    let session_start = r#"{"hook_event_name":"SessionStart","session_id":"client-test","source":"startup"}"#;
    let started = std::time::Instant::now();
    let (code, stdout) = finish(
        child_process::spawn(
            client(&url)
                .arg("--ensure-runtime")
                .arg("--config")
                .arg(&config)
                .arg("--data-dir")
                .arg(&data),
        )
        .expect("the hook client spawns"),
        session_start,
    );
    assert_eq!(code, 2, "a missing policy blocks: {stdout}");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(10),
        "the hook failed fast, not after the health budget: {:?}",
        started.elapsed()
    );
    assert!(common::http(&format!("{url}/health"), "GET", None).is_none());
    assert!(!data.exists());
}

/// A start that fails blocks the hook like an unanswered one, without posting:
/// the executable is this binary, but the port belongs to something that
/// answers `/health` with neither `ok` nor a stale pid.
#[tokio::test(flavor = "multi_thread")]
async fn a_runtime_that_cannot_be_started_blocks_the_session_start_hook() {
    let url = serve(Router::new().route("/health", axum::routing::get(|| async { "someone else" }))).await;
    let dir = tempfile::tempdir().expect("a temp dir is creatable");
    let config = dir.path().join("appa.toml");
    let data = dir.path().join("data");
    let session_start = r#"{"hook_event_name":"SessionStart","session_id":"client-test","source":"startup"}"#;
    let (code, stdout) = tokio::task::spawn_blocking(move || {
        finish(
            child_process::spawn(
                client(&url)
                    .arg("--ensure-runtime")
                    .arg("--config")
                    .arg(&config)
                    .arg("--data-dir")
                    .arg(&data),
            )
            .expect("the hook client spawns"),
            session_start,
        )
    })
    .await
    .expect("the blocking task joins");
    assert_eq!(code, 2, "a runtime that cannot be started blocks: {stdout}");
    assert_eq!(stdout, "", "nothing is posted into a runtime that is not there");
}

/// The advice entry prints the session context in a protected session and
/// nothing outside one; it never blocks.
#[test]
fn the_session_context_entry_speaks_only_in_a_protected_session() {
    let gated = child_process::output(
        Command::new(built_binary())
            .arg("session-context")
            .env("APPA_GATE", "1"),
    )
    .expect("the binary runs");
    assert!(gated.status.success());
    assert!(!gated.stdout.is_empty(), "a protected session gets the advice");

    // A subagent's context is opened by its own event, which hears a hook
    // only through `additionalContext`.
    let subagent = child_process::output(
        Command::new(built_binary())
            .args(["session-context", "--subagent"])
            .env("APPA_GATE", "1"),
    )
    .expect("the binary runs");
    assert!(subagent.status.success());
    let heard: serde_json::Value = serde_json::from_slice(&subagent.stdout).expect("a subagent hears JSON");
    assert_eq!(heard["hookSpecificOutput"]["hookEventName"], "SubagentStart");
    assert_eq!(
        heard["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .map(str::as_bytes),
        Some(gated.stdout.as_slice()),
        "a subagent hears the same advice as the session"
    );

    let ungated = child_process::output(
        Command::new(built_binary())
            .arg("session-context")
            .env_remove("APPA_GATE"),
    )
    .expect("the binary runs");
    assert!(ungated.status.success());
    assert!(ungated.stdout.is_empty(), "an unprotected session hears nothing");
}

/// The channel a blocked call's reason takes. Claude Code shows the model what a blocking
/// hook wrote to stderr, not its response body, so a reason that never reaches that channel
/// is a reason nobody reads. The runtime's own detail has to survive the trip.
#[tokio::test(flavor = "multi_thread")]
async fn a_blocked_call_carries_the_runtimes_detail_on_stderr() {
    let url = serve(Router::new().route(
        "/hook",
        post(|_body: Bytes| async {
            (
                axum::http::StatusCode::CONFLICT,
                r#"{"protocol":1,"decision":"refuse","class":"storage","detail":"storage failure: disk full"}"#,
            )
        }),
    ))
    .await;
    let (code, stdout, stderr) = tokio::task::spawn_blocking(move || run_client_heard(&url, PRE_TOOL_USE))
        .await
        .expect("the blocking task joins");
    assert_eq!(code, 2, "a call that has not run is stopped by the exit code");
    assert!(
        stderr.contains("disk full"),
        "the runtime's own detail reaches the channel the harness shows: {stderr:?}"
    );
    // The answer's own rendering is printed beside the blocking exit. Claude Code reads
    // stdout only from a hook that exits zero, so this is for whoever runs the hook by hand;
    // stderr is what decides the call.
    assert!(
        stdout.contains("disk full"),
        "the refusal's own rendering still goes out: {stdout:?}"
    );
}

/// A withheld result takes the opposite pair of channels: the replacement goes to stdout
/// under a zero exit, and stderr still reports why, so the two are not confused for each
/// other. The withheld body reaches neither.
#[tokio::test(flavor = "multi_thread")]
async fn a_withheld_result_reports_on_stderr_while_its_replacement_takes_stdout() {
    let url = refused_url().await;
    let (code, stdout, stderr) = tokio::task::spawn_blocking(move || run_client_heard(&url, POST_TOOL_USE))
        .await
        .expect("the blocking task joins");
    assert_eq!(
        code, 0,
        "the harness applies a replacement only from a zero exit: {stdout}"
    );
    let answer: serde_json::Value = serde_json::from_str(&stdout).expect("the withholding renders as JSON");
    assert!(
        !answer["hookSpecificOutput"]["updatedToolOutput"].is_null(),
        "the produced output is replaced: {answer}"
    );
    assert!(
        !stderr.is_empty(),
        "a withholding says so on the channel the harness shows"
    );
    assert!(
        !stderr.contains("readme.txt") && !stdout.contains("readme.txt"),
        "the withheld body reaches neither channel: {stdout} {stderr}"
    );
}

/// A subagent's stop reports a return the child already produced, so it is answered the way
/// a result is: through what the client prints, under a zero exit. The child's message is
/// what must not cross while the runtime has not admitted it.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_child_end_withholds_the_return_it_reports() {
    for answer in [
        (
            axum::http::StatusCode::CONFLICT,
            r#"{"protocol":1,"decision":"refuse","class":"storage","detail":"storage failure: disk full"}"#,
        ),
        (axum::http::StatusCode::INTERNAL_SERVER_ERROR, "boom"),
    ] {
        let url = serve(Router::new().route("/hook", post(move |_body: Bytes| async move { answer }))).await;
        let (code, stdout) = tokio::task::spawn_blocking(move || run_client(&url, SUBAGENT_STOP))
            .await
            .expect("the blocking task joins");
        assert_eq!(
            code, 0,
            "a stop is answered by what the client prints, not by its exit: {answer:?} {stdout}"
        );
        let rendered: serde_json::Value = serde_json::from_str(&stdout).expect("the answer renders as JSON");
        assert_eq!(rendered["decision"], "block", "the stop is held: {rendered}");
        assert!(
            !stdout.contains("the child's secret"),
            "the return never crosses on a refusal: {stdout}"
        );
    }
}

/// The same stop where no runtime answers at all.
#[tokio::test(flavor = "multi_thread")]
async fn an_unanswered_child_end_withholds_the_return_it_reports() {
    let url = refused_url().await;
    let (code, stdout) = tokio::task::spawn_blocking(move || run_client(&url, SUBAGENT_STOP))
        .await
        .expect("the blocking task joins");
    assert_eq!(code, 0, "a stop is answered by what the client prints: {stdout}");
    let rendered: serde_json::Value = serde_json::from_str(&stdout).expect("the answer renders as JSON");
    assert_eq!(rendered["decision"], "block", "the stop is held: {rendered}");
    assert!(
        !stdout.contains("the child's secret"),
        "the return never crosses unanswered: {stdout}"
    );
}

/// A start inside a protected launch carries the launch, and a fork the session the
/// launcher was asked to fork; any other start carries no parent.
#[tokio::test(flavor = "multi_thread")]
async fn a_launched_start_carries_its_launch_and_a_fork_its_parent() {
    let posted = std::sync::Arc::new(std::sync::Mutex::new(Vec::<serde_json::Value>::new()));
    let sink = std::sync::Arc::clone(&posted);
    let url = serve(Router::new().route(
        "/hook",
        post(move |body: axum::body::Bytes| {
            let sink = std::sync::Arc::clone(&sink);
            async move {
                sink.lock()
                    .expect("the sink locks")
                    .push(serde_json::from_slice(&body).expect("the client posts JSON"));
                r#"{"protocol":1,"decision":"ack"}"#
            }
        }),
    ))
    .await;
    for source in ["fork", "clear"] {
        let url = url.clone();
        let start = format!(r#"{{"hook_event_name":"SessionStart","session_id":"client-test","source":"{source}"}}"#);
        let code = tokio::task::spawn_blocking(move || {
            let child = client(&url)
                .env("APPA_LAUNCH", "0b6c1f5e-8f0a-4a57-9d6e-2f7c3e1a9b10")
                .env("APPA_FORKED_FROM", "parent-session")
                .spawn()
                .expect("the hook client spawns");
            finish(child, &start).0
        })
        .await
        .expect("the blocking task joins");
        assert_eq!(code, 0);
    }
    let posted = posted.lock().expect("the sink locks");
    let fields = |event: &serde_json::Value| {
        (
            event["launch"].clone(),
            event["start"].clone(),
            event["forked_from"].clone(),
        )
    };
    let launch = serde_json::json!("0b6c1f5e-8f0a-4a57-9d6e-2f7c3e1a9b10");
    assert_eq!(
        posted.iter().map(fields).collect::<Vec<_>>(),
        vec![
            (
                launch.clone(),
                serde_json::json!("fork"),
                serde_json::json!("parent-session")
            ),
            (launch, serde_json::json!("clear"), serde_json::Value::Null),
        ]
    );
}

/// A held stop ends on the withheld return: the stop that carries it is let through whether
/// the runtime refuses it or does not answer at all, and prints no answer to hold it again.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_on_the_withheld_return_ends_the_subagent_the_runtime_cannot_check() {
    let mut stop: serde_json::Value = serde_json::from_str(SUBAGENT_STOP).expect("the stop is JSON");
    stop["last_assistant_message"] = serde_json::json!(appa_runtime::hooks::WITHHELD_RETURN);
    stop["stop_hook_active"] = serde_json::json!(true);
    let stop = stop.to_string();
    let refusing = serve(Router::new().route(
        "/hook",
        post(|_body: Bytes| async {
            (
                axum::http::StatusCode::CONFLICT,
                r#"{"protocol":1,"decision":"refuse","class":"storage","detail":"storage failure: disk full"}"#,
            )
        }),
    ))
    .await;
    for url in [refusing, refused_url().await] {
        let stop = stop.clone();
        let (code, stdout) = tokio::task::spawn_blocking(move || run_client(&url, &stop))
            .await
            .expect("the blocking task joins");
        assert_eq!((code, stdout.as_str()), (0, ""), "the stop ends the subagent");
    }
}

/// A stop whose bytes this codec cannot read takes the other channel. Nothing has been put
/// in front of the parent yet — the stop is where a return would cross — so the blocking
/// exit is what holds the child, and there is no replacement to print.
#[tokio::test(flavor = "multi_thread")]
async fn an_unreadable_stop_is_held_by_the_exit_code_with_nothing_printed() {
    let url = refused_url().await;
    let nameless = r#"{"hook_event_name":"SubagentStop","session_id":"client-test","last_assistant_message":"the child's secret"}"#;
    let (code, stdout) = tokio::task::spawn_blocking(move || run_client(&url, nameless))
        .await
        .expect("the blocking task joins");
    assert_eq!(code, 2, "a stop the codec cannot read is held by the exit code");
    assert_eq!(stdout, "", "nothing has crossed, so there is nothing to replace");
}
