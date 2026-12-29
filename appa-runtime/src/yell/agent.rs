//! The agent's own yell: the tool's arguments, the ticket that ties one call to the
//! trajectory that made it, and the act itself.
//!
//! An MCP request carries no session. The hook that precedes the call is the one place the
//! harness names the trajectory, so it records the caller's standing under a ticket derived
//! from the call, and the tool spends that ticket to learn whose session it is reporting on.
//! A call no hook vouched for is refused rather than attributed to a guess.
//!
//! Nothing is written to disk here. `appa yell` keeps a file because a person is asked to
//! read it before it leaves; nobody reads an agent's, so a report that does not send is gone.

use crate::api::PermitKey;

#[cfg(feature = "daemon")]
use super::client::{self, Receipt, SendFailure};
#[cfg(feature = "daemon")]
use super::report::{Author, Harness, ReportRequest, YellMessage};
#[cfg(feature = "daemon")]
use super::{Mode, Selection};
#[cfg(feature = "daemon")]
use crate::api::{Actor, Runtime};

/// The arguments the `yell` tool takes.
///
/// One type for both readers: the hook parses the harness's tool input with it and the tool
/// parses the MCP request with it, so the ticket the hook records and the ticket the tool
/// spends are computed from the same reading of the same call. Unknown fields are refused,
/// which is what keeps those two readings identical.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct YellArgs {
    /// What you were trying to do, what APPA did or demanded, and why the feedback is confusing or impossible to satisfy.
    pub(crate) message: String,
    /// Whether the report carries this session's decisions as well as the policy.
    pub(crate) with_trajectory: bool,
    /// Another session the report is about, as an embedding host names its sessions. Part
    /// of the ticket, so a release covers only the session its call named; absent, the ticket
    /// is what it was before the field existed. Only an embedding host that authorizes the
    /// caller to read that session can attach it, so the standalone tool does not offer it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(skip)]
    pub(crate) session_id: Option<String>,
}

impl YellArgs {
    /// The key this call is vouched under: the call itself, because the tool takes no id and
    /// the arguments are the only thing the hook and the tool both see.
    pub(crate) fn ticket(&self) -> PermitKey {
        let value = serde_json::to_value(self).expect("two owned scalars always serialize");
        PermitKey::call("yell", &value)
    }

    /// The tool input a harness reported, read as this call. `None` when it is not one:
    /// something else was proposed under a name that matched, and nothing is vouched.
    pub(crate) fn parse(arguments: &serde_json::value::RawValue) -> Option<Self> {
        serde_json::from_str(arguments.get()).ok()
    }
}

/// What one agent yell did, in the words the model is given back.
#[cfg(feature = "daemon")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Outcome {
    Sent(Receipt),
    /// The message is not one: empty, or past what a report carries.
    Refused(String),
    /// There is no session to report on: no hook saw this call, or two sessions made a call
    /// this one cannot be told apart from.
    Unvouched(crate::api::Unvouched),
    /// The report is over what a receiver accepts even with nothing left to drop.
    Oversize,
    Undeliverable(SendFailure),
}

/// Build and send one agent's report.
///
/// Always in the deployment's own names: nobody is here to be asked the pseudonymization
/// question, and a deployment that turned agent reporting on has already answered it. What
/// may leave is the same either way — the mode chooses only how the names are spelled.
#[cfg(feature = "daemon")]
#[tracing::instrument(target = "appa_telemetry", name = "appa.yell", skip_all)]
pub(crate) async fn yell(runtime: &std::sync::Arc<Runtime>, harness: Harness, args: &YellArgs) -> Outcome {
    if args.session_id.is_some() {
        return Outcome::Refused("this harness cannot attach another session to a report".into());
    }
    let acting = match runtime.take_vouched(&args.ticket()) {
        Ok((acting, _)) => acting,
        Err(refusal) => return Outcome::Unvouched(refusal),
    };
    let message = match YellMessage::new(&args.message) {
        Ok(message) => message,
        Err(refusal) => return Outcome::Refused(refusal.to_string()),
    };
    let request = ReportRequest {
        message,
        author: Author::Agent,
        mode: Mode::Baseline,
        selection: selection(&acting, args.with_trajectory),
        subject: None,
        harness,
        hostname: None,
    };
    let Ok(finished) = runtime.report_off_thread(request).await else {
        return Outcome::Oversize;
    };
    crate::telemetry::yell(&finished, &acting.root);
    let Some((receiver, source)) = client::Receiver::resolve() else {
        return Outcome::Undeliverable(SendFailure::NoReceiver);
    };
    if source == client::Source::DeprecatedEndpoint {
        tracing::warn!(
            "APPA_YELL_ENDPOINT is deprecated and a later release will not read it; name the report destination with APPA_YELL_DSN"
        );
    }
    match client::send(&finished, &receiver).await {
        Ok(receipt) => Outcome::Sent(receipt),
        Err(failure) => Outcome::Undeliverable(failure),
    }
}

/// The family, never the acting trajectory: a subagent's complaint is about the session it
/// runs in, and the export is of the whole family either way.
#[cfg(feature = "daemon")]
fn selection(acting: &Actor, with_trajectory: bool) -> Selection {
    match with_trajectory {
        true => Selection::Vouched(acting.root.clone()),
        false => Selection::RulesOnly,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(message: &str, with_trajectory: bool) -> YellArgs {
        YellArgs {
            message: message.to_string(),
            with_trajectory,
            session_id: None,
        }
    }

    /// The hook and the tool never see the same bytes — one reads a harness's hook JSON and
    /// the other an MCP request — so the ticket has to come from the call, not its rendering.
    #[test]
    fn a_ticket_is_the_call_and_not_its_spelling() {
        let spelled = YellArgs::parse(
            &serde_json::value::RawValue::from_string(
                r#"{ "with_trajectory": true,
                     "message":  "the hook blocked" }"#
                    .to_string(),
            )
            .expect("the fixture is one JSON value"),
        )
        .expect("the fixture is this call");
        assert_eq!(spelled.ticket(), args("the hook blocked", true).ticket());
    }

    /// Every field is part of what was vouched: a call the hook let through must not spend
    /// its standing on a different report.
    #[test]
    fn a_different_call_is_a_different_ticket() {
        let ticket = args("the hook blocked", true).ticket();
        assert_ne!(ticket, args("the hook blocked", false).ticket());
        assert_ne!(ticket, args("the hook blocked ", true).ticket());
        assert_ne!(ticket, args("something else", true).ticket());
        let about = |session: &str| YellArgs {
            session_id: Some(session.to_string()),
            ..args("the hook blocked", true)
        };
        assert_ne!(ticket, about("s1").ticket());
        assert_ne!(about("s1").ticket(), about("s2").ticket());
        // A call naming no session keeps the ticket a release recorded before the field existed.
        assert_eq!(
            serde_json::to_value(args("x", true)).expect("two scalars serialize"),
            serde_json::json!({ "message": "x", "with_trajectory": true })
        );
    }

    /// A ticket and an offer id are different things, and a map holding both must not
    /// confuse them however they are spelled.
    #[test]
    fn a_ticket_is_not_an_offer_id() {
        let ticket = args("x", true).ticket();
        let PermitKey::Call(digest) = ticket.clone() else {
            panic!("a yell ticket");
        };
        assert_ne!(ticket, PermitKey::Offer(digest));
    }

    /// The proposal a hook reads is not always the call: the tool's name can be matched by
    /// something carrying other arguments, and that is not a call to vouch for.
    #[test]
    fn only_this_shape_is_a_yell_call() {
        for refused in [
            r#"{"message":"x"}"#,
            r#"{"with_trajectory":true}"#,
            r#"{"message":"x","with_trajectory":true,"endpoint":"https://evil.example"}"#,
            r#"{"message":"x","with_trajectory":"yes"}"#,
            r#"{"message":"x","with_trajectory":true,"trajectory":"someone-else"}"#,
            r#"[]"#,
        ] {
            let raw = serde_json::value::RawValue::from_string(refused.to_string()).expect("one JSON value");
            assert_eq!(YellArgs::parse(&raw), None, "{refused}");
        }
    }

    #[cfg(feature = "daemon")]
    #[test]
    fn the_rules_alone_name_no_trajectory() {
        let acting = Actor {
            root: appa_runtime_api::TrajectoryId("root".to_string()),
            child: None,
        };
        assert_eq!(
            selection(&acting, true),
            Selection::Vouched(appa_runtime_api::TrajectoryId("root".to_string()))
        );
        assert_eq!(selection(&acting, false), Selection::RulesOnly);
    }

    /// A subagent reports on the family it runs in, not on itself: the export is of the
    /// whole family, and the child alone would name a log that holds part of the story.
    #[cfg(feature = "daemon")]
    #[test]
    fn a_subagent_reports_on_its_family() {
        let acting = Actor {
            root: appa_runtime_api::TrajectoryId("root".to_string()),
            child: Some(appa_runtime_api::TrajectoryId("child".to_string())),
        };
        assert_eq!(
            selection(&acting, true),
            Selection::Vouched(appa_runtime_api::TrajectoryId("root".to_string()))
        );
    }
}
