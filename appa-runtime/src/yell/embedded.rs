//! Reporting for an authenticated host that embeds the runtime in its own process.
use std::sync::Arc;

use super::{
    Mode, Selection, YellArgs, client,
    report::{Author, Harness, HarnessName, ReportRequest, YellMessage},
};
use crate::api::{Actor, Runtime};
use appa_runtime_api::TrajectoryId;

/// Host-supplied context and tool arguments. The destination and actor must come
/// from the embedding host, never from model-controlled tool arguments.
pub struct Request {
    pub actor: Actor,
    /// The name the receiver files this host's reports under.
    pub harness: HarnessName,
    /// The DSN of the Sentry project the report is sent to. A host that keeps its own copy
    /// names a loopback listener here, in DSN form, and forwards what arrives.
    pub dsn: String,
    /// Public deployment hostname. Do not supply a machine name or a full URL.
    pub hostname: Option<String>,
    pub message: String,
    pub with_trajectory: bool,
    /// Another session the report is about, which the host has authorized this actor to read.
    pub subject: Option<Subject>,
}

/// A session the report is about besides the caller's own: the id as the yell call named
/// it, and the root the host resolved it to after checking the caller may read it.
pub struct Subject {
    pub session_id: String,
    pub root: TrajectoryId,
}

/// Send a report using the same field classification, size limits, event
/// and transport as the standalone runtime. Requires a released yell call from
/// this actor's hook and the deployment's explicit reporting opt-in.
#[tracing::instrument(target = "appa_telemetry", name = "appa.yell", skip_all)]
pub async fn send(runtime: &Arc<Runtime>, request: Request) -> Result<String, String> {
    if !runtime.agent_yell() {
        return Err("Agent reporting is disabled".into());
    }
    if request.hostname.as_ref().is_some_and(|host| {
        host.is_empty()
            || host.len() > 253
            || !host
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
    }) {
        return Err("Invalid reporting hostname".into());
    }
    let (session_id, subject) = match request.subject {
        Some(Subject { session_id, root }) => (Some(session_id), Some(root)),
        None => (None, None),
    };
    let args = YellArgs {
        message: request.message,
        with_trajectory: request.with_trajectory,
        session_id,
    };
    let message = YellMessage::new(&args.message).map_err(|error| error.to_string())?;
    let receiver = client::Receiver::parse(&request.dsn).ok_or_else(|| {
        "The reporting destination must be a DSN over HTTPS, or over HTTP to a loopback address".to_string()
    })?;
    let (acting, _) = runtime
        .take_vouched_by(&args.ticket(), &request.actor)
        .map_err(|_| "No unambiguous released yell call exists for this request".to_string())?;
    let report = ReportRequest {
        message,
        author: Author::Agent,
        mode: Mode::Baseline,
        selection: if args.with_trajectory {
            Selection::Vouched(acting.root.clone())
        } else {
            Selection::RulesOnly
        },
        // The caller's own family is already the report's trajectory.
        subject: subject.filter(|root| !(args.with_trajectory && *root == acting.root)),
        harness: Harness::Embedded(request.harness),
        hostname: request.hostname,
    };
    let finished = runtime
        .report_off_thread(report)
        .await
        .map_err(|_| "The report is too large to send".to_string())?;
    crate::telemetry::yell(&finished, &acting.root);
    let receipt = client::send(&finished, &receiver)
        .await
        .map_err(|error| error.to_string())?;
    Ok(receipt.receipt_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        config::{Config, HostDefaults},
        hooks,
    };
    use appa_eventlog::{Backend, LogStore};
    use appa_runtime_api::{HookDecision, HookEvent, ProposedCall, TrajectoryId};
    use std::time::Duration;

    fn runtime(enabled: bool) -> Arc<Runtime> {
        let mut config = Config::hosted(
            "[policy]\nversion=2\n[[policy.tool]]\nname='yell'\ndelta={}\n",
            HostDefaults::new(Duration::from_secs(1), 4096),
            |_| None,
        )
        .unwrap();
        config.reporting.agent_yell = enabled;
        Arc::new(Runtime::open_with_store(config, Arc::new(LogStore::open(Backend::Memory).unwrap()), None).unwrap())
    }

    fn request() -> Request {
        Request {
            actor: Actor {
                root: TrajectoryId("private-session-id".into()),
                child: None,
            },
            harness: HarnessName::parse("test-platform").expect("a harness name"),
            dsn: "http://key@127.0.0.1:1/1".into(),
            hostname: Some("platform.example.com".into()),
            message: "The feedback is confusing".into(),
            with_trajectory: true,
            subject: None,
        }
    }

    async fn release(runtime: &Runtime, request: &Request) {
        runtime.create_session(request.actor.root.clone(), None).unwrap();
        let mut arguments =
            serde_json::json!({ "message": request.message, "with_trajectory": request.with_trajectory });
        if let Some(subject) = &request.subject {
            arguments["session_id"] = subject.session_id.clone().into();
        }
        let call = ProposedCall {
            tool: "yell".into(),
            arguments: serde_json::value::to_raw_value(&arguments).unwrap(),
            cwd: None,
        };
        assert!(matches!(
            hooks::handle(
                runtime,
                HookEvent::ToolCall {
                    actor: request.actor.clone(),
                    call,
                    call_id: None,
                    spawn: None,
                    prompt: None,
                    ruling: None,
                    declares: None,
                }
            )
            .await,
            HookDecision::AllowCall { .. }
        ));
    }

    #[test]
    fn a_harness_name_is_spelled_as_a_package_name_within_a_bound() {
        assert!(HarnessName::parse("test-platform").is_ok());
        for invalid in [
            "",
            "Test Platform",
            "-lead",
            &"a".repeat(HarnessName::MAX_LEN + 1),
            "claude-code",
            "kagent",
            "embedded",
        ] {
            assert!(HarnessName::parse(invalid).is_err(), "{invalid:?}");
        }
    }

    #[tokio::test]
    async fn refuses_disabled_unvouched_and_cross_session_reports() {
        assert!(send(&runtime(false), request()).await.is_err());
        let runtime = runtime(true);
        let mut invalid = request();
        invalid.hostname = Some("https://user:secret@example.com/path".into());
        assert!(send(&runtime, invalid).await.is_err());
        assert!(send(&runtime, request()).await.is_err());
        let mut request = request();
        release(&runtime, &request).await;
        request.actor.root = TrajectoryId("other-session".into());
        assert!(send(&runtime, request).await.is_err());
    }

    /// A request refused for its destination leaves the release for a correct one.
    #[tokio::test]
    async fn an_invalid_destination_leaves_the_release_unspent() {
        let runtime = runtime(true);
        let mut request = request();
        release(&runtime, &request).await;
        let ticket = YellArgs {
            message: request.message.clone(),
            with_trajectory: request.with_trajectory,
            session_id: None,
        }
        .ticket();
        request.dsn = "http://key@example.com/1".into();
        assert!(send(&runtime, request).await.is_err());
        assert!(runtime.take_vouched(&ticket).is_ok(), "the release is still there");
    }

    /// A request under another session, or another actor in this one, cannot spend this
    /// actor's release.
    #[tokio::test]
    async fn a_cross_session_request_leaves_the_release_unspent() {
        let runtime = runtime(true);
        let request = request();
        release(&runtime, &request).await;
        let mut foreign_root = super::tests::request();
        foreign_root.actor.root = TrajectoryId("other-session".into());
        let mut foreign_child = super::tests::request();
        foreign_child.actor.child = Some(TrajectoryId("a-subagent".into()));
        for foreign in [foreign_root, foreign_child] {
            assert!(send(&runtime, foreign).await.is_err());
        }
        let ticket = YellArgs {
            message: request.message.clone(),
            with_trajectory: request.with_trajectory,
            session_id: None,
        }
        .ticket();
        assert_eq!(runtime.take_vouched(&ticket).map(|(actor, _)| actor), Ok(request.actor));
    }

    type Received = tokio::sync::mpsc::Receiver<(axum::http::HeaderMap, axum::body::Bytes)>;

    /// A loopback receiver that hands each report it accepts to the test.
    fn receiver() -> (String, Received, tokio::task::JoinHandle<()>) {
        let (tx, rx) = tokio::sync::mpsc::channel(1);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let app = axum::Router::new().route(
            "/api/7/envelope/",
            axum::routing::post(
                move |headers: axum::http::HeaderMap, body: axum::body::Bytes| async move {
                    tx.send((headers, body)).await.unwrap();
                    axum::Json(serde_json::json!({ "id": "ignored" }))
                },
            ),
        );
        let server = tokio::spawn(async move {
            let listener = tokio::net::TcpListener::from_std(listener).unwrap();
            axum::serve(listener, app).await.unwrap();
        });
        (format!("http://capture@{address}/7"), rx, server)
    }

    /// The document behind an envelope's attachment.
    fn decoded(body: &[u8]) -> serde_json::Value {
        let sent = client::sent::read_envelope(axum::http::HeaderMap::new(), body);
        let mut plain = String::new();
        std::io::Read::read_to_string(
            &mut flate2::read::GzDecoder::new(sent.attachment.as_slice()),
            &mut plain,
        )
        .unwrap();
        serde_json::from_str(&plain).unwrap()
    }

    fn subject(session_id: &str, root: &str) -> Option<Subject> {
        Some(Subject {
            session_id: session_id.into(),
            root: TrajectoryId(root.into()),
        })
    }

    /// An investigator's report carries the investigated session beside its own, numbered
    /// from one token map; a report naming no session carries no `subject` at all.
    #[tokio::test]
    async fn a_named_subject_is_exported_beside_the_callers_trajectory() {
        let (dsn, mut rx, server) = receiver();
        let runtime = runtime(true);
        let mut investigated = request();
        investigated.actor.root = TrajectoryId("investigated-session".into());
        investigated.message = "The investigated session was blocked".into();
        release(&runtime, &investigated).await;

        let mut request = request();
        request.dsn = dsn.clone();
        request.subject = subject("investigated", "investigated-session");
        release(&runtime, &request).await;
        send(&runtime, request).await.unwrap();
        let (_, body) = rx.recv().await.unwrap();
        let document = decoded(&body);
        let branches = |section: &str| document[section]["branches"].as_array().unwrap().clone();
        let [own] = branches("trajectory").try_into().unwrap();
        let [about] = branches("subject").try_into().unwrap();
        assert_eq!(own["yelling"], true);
        assert_eq!(about["yelling"], false);
        assert_ne!(own["id"], about["id"], "one token map numbers both trajectories");
        assert!(!document["subject"]["facts"].as_array().unwrap().is_empty());

        let mut plain = super::tests::request();
        plain.actor.root = TrajectoryId("plain-session".into());
        plain.dsn = dsn;
        release(&runtime, &plain).await;
        send(&runtime, plain).await.unwrap();
        let (_, body) = rx.recv().await.unwrap();
        assert!(decoded(&body).get("subject").is_none());
        server.abort();
    }

    /// The release covers the session its call named: a host cannot attach a session the
    /// released call did not name, nor drop one it did.
    #[tokio::test]
    async fn a_subject_the_released_call_did_not_name_is_refused() {
        let runtime = runtime(true);
        let mut named = request();
        named.subject = subject("investigated", "investigated-session");
        release(&runtime, &named).await;
        let mut other = request();
        other.subject = subject("someone-else", "someone-else-session");
        let unreleased = "No unambiguous released yell call exists for this request";
        assert_eq!(send(&runtime, other).await.unwrap_err(), unreleased);
        assert_eq!(send(&runtime, request()).await.unwrap_err(), unreleased);
    }

    #[tokio::test]
    async fn sends_a_filtered_report_as_an_event_and_consumes_the_release() {
        let (dsn, mut rx, server) = receiver();
        let runtime = runtime(true);
        let mut request = request();
        request.dsn = dsn;
        release(&runtime, &request).await;
        let receipt = send(&runtime, request).await.unwrap();
        let (headers, body) = rx.recv().await.unwrap();
        assert!(
            headers["x-sentry-auth"]
                .to_str()
                .unwrap()
                .contains("sentry_key=capture,")
        );
        let sent = client::sent::read_envelope(headers, &body);
        assert_eq!(sent.event["event_id"], receipt);
        assert_eq!(sent.event["tags"]["harness"], "test-platform");
        assert_eq!(sent.event["tags"]["hostname"], "platform.example.com");
        assert_eq!(sent.event["message"]["formatted"], "The feedback is confusing");
        assert!(!sent.event.to_string().contains("private-session-id"));
        let document = decoded(&body);
        let plain = document.to_string();
        assert_eq!(document["runtime"]["serving"]["harness"], "test-platform");
        assert_eq!(document["schema"], "openappa.yell.v1");
        assert_eq!(document["runtime"]["serving"]["hostname"], "platform.example.com");
        assert!(!plain.contains("private-session-id"));
        assert!(
            send(&runtime, super::tests::request())
                .await
                .unwrap_err()
                .contains("released")
        );
        server.abort();
    }
}
