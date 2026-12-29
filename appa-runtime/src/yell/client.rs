//! Putting a finished report on the wire.
//!
//! A report goes to a Sentry project as one event with the gzipped document attached. The
//! destination is a DSN: public by construction, compiled into every release build, and
//! enough to send an event and nothing else. So nothing here is access control, and whoever
//! reads a report treats every field of it as written by its sender.
//!
//! The event is built here, field by field, and by nothing else. It carries the message and
//! a few labels the document already holds, and nothing about the machine it left: no host
//! name, no user, no operating system, and an instruction that the address the request came
//! from is not to be kept. What the document may hold is decided before it reaches this
//! module; what travels beside it is decided in [`event`].
//!
//! A deployment that set `APPA_YELL_ENDPOINT` to a receiver of its own is still served, in the
//! protocol that receiver speaks: the gzipped document, signed with the salt in `salt.txt`.
//! That form is deprecated in favour of a DSN; see [`Receiver::resolve`].
//!
//! There is no outbox and no background retry. A send either finishes while the person waits
//! or fails, and a failed send leaves the report on disk with its path printed. The next yell
//! is a new report with a new id, which is the honest thing: a resend hours later of a
//! session's decisions is a different report about a different moment.

use std::time::Duration;

use hmac::{KeyInit, Mac};
use sha2::Digest;

use super::report::Finished;

/// Where reports go, compiled in. A release build always carries one — `build.rs` refuses to
/// produce a release without it, because a binary that cannot send says nothing about why and
/// the feature would ship inert. A development build carries none and refuses cleanly rather
/// than posting a session's decisions to a guess.
const DSN: &str = match option_env!("APPA_YELL_COMPILED_DSN") {
    Some(dsn) => dsn,
    None => "",
};

/// Where a destination came from, so the question before sending can say when an override
/// rather than the compiled-in destination is in effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source {
    CompiledIn,
    Environment,
    /// `APPA_YELL_ENDPOINT`, the deprecated way to name a receiver of one's own.
    DeprecatedEndpoint,
}

/// One Sentry project a report may be sent to: where its envelopes are posted, and the
/// public key that names the project's client key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Project {
    envelope: reqwest::Url,
    key: String,
}

/// What a receiver is sent, which is decided by how it was named.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Destination {
    /// A Sentry project, named by a DSN: one event with the document attached.
    Project(Project),
    /// A deployment's own receiver, named by a URL: the gzipped document, signed. Deprecated.
    Endpoint(reqwest::Url),
}

/// One place a report may be sent.
///
/// Parsed rather than kept as a string, so the host an address reads as is the host the
/// request reaches. A DSN's user part is the project's public key and is sent as a header,
/// never as credentials; a DSN that also carries a password is the retired secret form and
/// is refused, and so is a receiver URL that carries any credentials at all:
/// `https://approved.example@evil.example/` reads as one host and connects to another. No
/// prompt shows the address: the CLI's question names only its
/// [`Source`], `--yes` skips that question, and an agent's report is sent without one.
///
/// The two variants are not decoration. A proxy between here and a real receiver is a normal
/// way to reach the internet and is honoured; a proxy between here and this same machine is
/// never right, and would relay a report that was only ever meant to cross a socket. Only a
/// plain `http://` loopback address is [`Receiver::Loopback`] and bypasses proxies; an
/// `https://` address is [`Receiver::Secure`] and keeps the proxy settings even on loopback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Receiver {
    /// A real receiver, always over TLS.
    Secure(Destination),
    /// A receiver on this machine, in the clear. This is how a test points at a local one,
    /// and how an embedding host takes a copy of the report before it forwards it.
    Loopback(Destination),
}

impl Receiver {
    /// The receiver this run will use and where its address came from, or `None` when
    /// there is none to use.
    ///
    /// `APPA_YELL_DSN` overrides the compiled destination. It is not a hole in consent:
    /// whoever set it in this process's environment chose where reports go, and the
    /// question that asks before sending says an override is in effect. Plaintext is
    /// refused unless it is this machine, so an override cannot downgrade a real send to
    /// `http://`.
    ///
    /// `APPA_YELL_ENDPOINT` is the override earlier builds read, and names a receiver of the
    /// deployment's own. It is honoured when no DSN is set, so a deployment that upgrades
    /// keeps reporting to where it chose, and its callers say it is deprecated.
    pub(crate) fn resolve() -> Option<(Self, Source)> {
        // An empty value is no override: an image built without a DSN still exports the
        // variable.
        let set = |name: &str| std::env::var(name).ok().filter(|value| !value.trim().is_empty());
        if let Some(dsn) = set("APPA_YELL_DSN") {
            return Self::parse(&dsn).map(|receiver| (receiver, Source::Environment));
        }
        if let Some(endpoint) = set("APPA_YELL_ENDPOINT") {
            return Self::parse_endpoint(&endpoint).map(|receiver| (receiver, Source::DeprecatedEndpoint));
        }
        Self::parse(DSN).map(|receiver| (receiver, Source::CompiledIn))
    }

    /// A DSN: HTTPS anywhere, or plain HTTP only to this machine; a public key and no
    /// password; and a numeric project as the last path segment.
    pub(crate) fn parse(dsn: &str) -> Option<Self> {
        let parsed = reqwest::Url::parse(dsn.trim()).ok()?;
        let key = parsed.username().to_owned();
        // The key travels in a header, so it is held to what a key is made of.
        if key.is_empty() || !key.bytes().all(|byte| byte.is_ascii_alphanumeric()) || parsed.password().is_some() {
            return None;
        }
        if parsed.query().is_some() || parsed.fragment().is_some() {
            return None;
        }
        // Everything before the project is a path prefix a self-hosted Sentry may sit under.
        let (prefix, project) = parsed.path().rsplit_once('/')?;
        if project.is_empty() || !project.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let mut envelope = parsed.clone();
        envelope.set_username("").ok()?;
        envelope.set_path(&format!("{prefix}/api/{project}/envelope/"));
        Self::reaching(&parsed, Destination::Project(Project { envelope, key }))
    }

    /// A receiver of the deployment's own, named by URL: HTTPS anywhere, or plain HTTP only
    /// to this machine, and credentials nowhere.
    fn parse_endpoint(url: &str) -> Option<Self> {
        let parsed = reqwest::Url::parse(url.trim()).ok()?;
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return None;
        }
        Self::reaching(&parsed, Destination::Endpoint(parsed.clone()))
    }

    fn reaching(address: &reqwest::Url, destination: Destination) -> Option<Self> {
        match address.scheme() {
            "https" => Some(Self::Secure(destination)),
            "http" if is_loopback(address) => Some(Self::Loopback(destination)),
            _ => None,
        }
    }

    fn destination(&self) -> &Destination {
        match self {
            Self::Secure(destination) | Self::Loopback(destination) => destination,
        }
    }
}

/// Whether a parsed URL names this machine by address. A host *name* is not loopback here,
/// whatever a resolver would say about it today.
pub(crate) fn is_loopback(url: &reqwest::Url) -> bool {
    match url.host() {
        Some(url::Host::Ipv4(address)) => address.is_loopback(),
        Some(url::Host::Ipv6(address)) => address.is_loopback(),
        _ => false,
    }
}

/// What a deployment's own receiver checks a report against: a salt that ships in this
/// repository and is public by construction. It is a filter that turns away a process that
/// posts to the receiver by accident, and proves nothing about who sent a report.
const SALT: &str = include_str!("salt.txt");

/// How long one attempt may take, and how long to wait before the attempts after the first.
const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(10);
const BACKOFF: [Duration; 2] = [Duration::from_secs(1), Duration::from_secs(3)];

/// What a sent report is known by.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub(crate) struct Receipt {
    /// A name for the stored report, which a person can quote. For a Sentry project it is
    /// the id of the event the report was sent as, derived from the document, so the same
    /// report always has the same one.
    pub(crate) receipt_id: String,
    /// True when a deployment's own receiver says these exact bytes had already arrived.
    #[serde(default)]
    pub(crate) duplicate: bool,
}

/// Why a report did not arrive. A class rather than the transport's message, because that
/// message names hosts and paths and this one is printed for a person to read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum SendFailure {
    #[error(
        "this build has no report destination compiled in, so there is nowhere to send the report; set APPA_YELL_DSN in the environment to name one"
    )]
    NoReceiver,
    #[error("the receiver could not be reached after {attempts} attempts")]
    Unreachable { attempts: u32 },
    #[error("the receiver refused the report with status {status}")]
    Refused { status: u16 },
    #[error("the receiver accepted the report but answered something this build cannot read")]
    UnreadableReceipt,
}

/// Post one report, retrying only what is worth retrying.
///
/// The same bytes go up every time, under the same event id or the same digest, so a
/// receiver that took the report and lost the answer keeps one report rather than two.
pub(crate) async fn send(finished: &Finished, receiver: &Receiver) -> Result<Receipt, SendFailure> {
    crate::tls::install_crypto_provider();
    let client = reqwest::Client::builder()
        .timeout(ATTEMPT_TIMEOUT)
        // A redirect is another destination, and the person approved this one.
        .redirect(reqwest::redirect::Policy::none());
    let client = match receiver {
        // Reaching a real receiver through a proxy is how many machines reach anything.
        Receiver::Secure(_) => client,
        // Reaching *this machine* through a proxy is never right, and would relay a report
        // that was only ever meant to cross a socket.
        Receiver::Loopback(_) => client.no_proxy(),
    };
    let client = client.build().map_err(|_| SendFailure::Unreachable { attempts: 0 })?;
    let request = match receiver.destination() {
        Destination::Project(project) => Request::event(&client, project, finished),
        Destination::Endpoint(url) => Request::signed(&client, url, finished),
    };

    let mut attempt = 0;
    loop {
        let answer = request
            .builder
            .try_clone()
            .expect("a request with a buffered body can be sent again")
            .send()
            .await;
        let outcome = match answer {
            Ok(response) => read(response, request.event_id.as_deref()).await,
            // A transport error is a connect failure or a timeout; both are worth another try.
            Err(_) => Err(Attempt::Retry(SendFailure::Unreachable { attempts: attempt + 1 })),
        };
        match outcome {
            Ok(receipt) => return Ok(receipt),
            Err(Attempt::Give(failure)) => return Err(failure),
            Err(Attempt::Retry(failure)) => match BACKOFF.get(attempt as usize) {
                Some(wait) => {
                    tokio::time::sleep(*wait).await;
                    attempt += 1;
                }
                None => return Err(failure),
            },
        }
    }
}

/// One report as a request, ready to be sent as many times as it takes.
struct Request {
    builder: reqwest::RequestBuilder,
    /// The id this client gave the event. A Sentry project is not asked for a receipt: the
    /// id is the receipt. `None` for a deployment's own receiver, which answers with one.
    event_id: Option<String>,
}

impl Request {
    /// One envelope for a Sentry project. The key names the project's client key in a
    /// header; it is not a credential and the URL carries none.
    fn event(client: &reqwest::Client, project: &Project, finished: &Finished) -> Self {
        let event_id = event_id(&finished.plain);
        let auth = format!(
            "Sentry sentry_version=7, sentry_key={}, sentry_client={CLIENT}/{}",
            project.key,
            env!("CARGO_PKG_VERSION")
        );
        Self {
            builder: client
                .post(project.envelope.clone())
                .header("Content-Type", "application/x-sentry-envelope")
                .header("X-Sentry-Auth", auth)
                .body(envelope(&event_id, finished)),
            event_id: Some(event_id),
        }
    }

    /// The gzipped document and its signature, for a deployment's own receiver.
    fn signed(client: &reqwest::Client, url: &reqwest::Url, finished: &Finished) -> Self {
        Self {
            builder: client
                .post(url.clone())
                .header("Content-Type", "application/json")
                .header("Content-Encoding", "gzip")
                .header("X-Appa-Signature", signature(&finished.plain))
                .body(finished.gzipped.clone()),
            event_id: None,
        }
    }
}

/// Whether a failure is worth another identical request.
enum Attempt {
    Retry(SendFailure),
    Give(SendFailure),
}

/// What a receipt may weigh. It is two short strings; anything larger is a receiver that is
/// broken or is not one, and either way this process will not hold it in memory to find out.
const MAX_RECEIPT_BYTES: usize = 64 * 1024;

async fn read(response: reqwest::Response, event_id: Option<&str>) -> Result<Receipt, Attempt> {
    let status = response.status();
    if status.is_success() {
        // A Sentry project's answer is its status. The event's id is this client's own, so
        // nothing in the body is needed and none of it is read.
        if let Some(event_id) = event_id {
            return Ok(Receipt {
                receipt_id: event_id.to_owned(),
                duplicate: false,
            });
        }
        // The report is already stored by the time the receipt is written, so losing the body
        // in transit is exactly the case the digest exists for: the same bytes go up again and
        // come back marked as the duplicate they are. A body that arrives whole and does not
        // parse is a different thing, and retrying it changes nothing.
        return match bounded_body(response, MAX_RECEIPT_BYTES).await {
            Err(BodyRefusal::Transport) => Err(Attempt::Retry(SendFailure::UnreadableReceipt)),
            Err(BodyRefusal::TooLarge) => Err(Attempt::Give(SendFailure::UnreadableReceipt)),
            Ok(body) => {
                serde_json::from_slice::<Receipt>(&body).map_err(|_| Attempt::Give(SendFailure::UnreadableReceipt))
            }
        };
    }
    let failure = SendFailure::Refused {
        status: status.as_u16(),
    };
    // A timed-out request and a server fault are the receiver's own transient states, and so
    // is a 429 from a deployment's own receiver. A 429 from a Sentry project is a rate limit
    // or a spent quota, which holds for longer than a person waits. Every other refusal is
    // about these bytes, which do not change between attempts.
    let transient = match status.as_u16() {
        408 => true,
        429 => event_id.is_none(),
        _ => status.is_server_error(),
    };
    match transient {
        true => Err(Attempt::Retry(failure)),
        false => Err(Attempt::Give(failure)),
    }
}

/// Why a body did not arrive whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BodyRefusal {
    Transport,
    TooLarge,
}

/// One response body, read a chunk at a time and refused the moment it passes `cap`.
///
/// Neither side of this exchange has earned the right to decide how much memory this process
/// commits: the receiver is somebody else's service, and the runtime a `yell` asks may not be
/// a runtime at all. A declared content length is a claim, not a bound, so the count is of
/// bytes actually taken.
pub(crate) async fn bounded_body(mut response: reqwest::Response, cap: usize) -> Result<Vec<u8>, BodyRefusal> {
    let mut body = Vec::new();
    loop {
        match response.chunk().await {
            Err(_) => return Err(BodyRefusal::Transport),
            Ok(None) => return Ok(body),
            Ok(Some(chunk)) => {
                if body.len() + chunk.len() > cap {
                    return Err(BodyRefusal::TooLarge);
                }
                body.extend_from_slice(&chunk);
            }
        }
    }
}

/// `v1=<hex HMAC-SHA256(salt, plain bytes)>` over the document, not the gzip: a deployment's
/// own receiver verifies what it is going to parse.
fn signature(plain: &[u8]) -> String {
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(SALT.trim().as_bytes())
        .expect("HMAC-SHA256 accepts a key of any length");
    mac.update(plain);
    format!("v1={}", crate::engine::hex(&mac.finalize().into_bytes()))
}

/// The name this client gives itself, in the request and in the event.
const CLIENT: &str = "appa.yell";

/// The file the document is attached as.
const ATTACHMENT: &str = "report.json.gz";

/// The event's id: the first half of the document's SHA-256, as 32 hex characters.
///
/// Derived rather than generated, so a retry of the same report is the same event, and
/// derived from the bytes rather than taken from the document's own `report_id`, which is
/// whatever the sender wrote.
fn event_id(plain: &[u8]) -> String {
    crate::engine::hex(&sha2::Sha256::digest(plain)[..16])
}

/// One envelope: the event, then the gzipped document as its attachment.
///
/// The envelope names no DSN. The request's header says which project it is for, so an
/// embedding host that takes a copy on loopback can forward these bytes unchanged.
fn envelope(event_id: &str, finished: &Finished) -> Vec<u8> {
    let event = serde_json::to_vec(&event(event_id, &finished.plain)).expect("an event is plain data and serializes");
    let mut body = Vec::with_capacity(finished.gzipped.len() + event.len() + 512);
    let mut line = |value: serde_json::Value, payload: Option<&[u8]>| {
        body.extend_from_slice(value.to_string().as_bytes());
        body.push(b'\n');
        if let Some(payload) = payload {
            body.extend_from_slice(payload);
            body.push(b'\n');
        }
    };
    line(serde_json::json!({ "event_id": event_id }), None);
    line(
        serde_json::json!({ "type": "event", "length": event.len(), "content_type": "application/json" }),
        Some(&event),
    );
    line(
        serde_json::json!({
            "type": "attachment",
            "length": finished.gzipped.len(),
            "filename": ATTACHMENT,
            "content_type": "application/gzip",
            "attachment_type": "event.attachment",
        }),
        Some(&finished.gzipped),
    );
    body
}

/// How much of a message the event repeats. The document holds all of it; the event's copy
/// is what a reader sees first, and Sentry cuts a longer one off without saying so.
const MAX_EVENT_MESSAGE_BYTES: usize = 8 * 1024;

/// What a reader sees before opening the attachment: the message, and the labels a report
/// is sorted by.
///
/// Every value comes from the document, which is everything that was approved to leave, and
/// each label is held to the few shapes it can take; anything else reads as `unknown`. This
/// function adds nothing of its own about the machine or the person. It sets no user, no
/// server name and no device or operating-system context, and `infer_ip: never` tells Sentry
/// not to record the address the request came from.
///
/// The fingerprint is the event's own id, so each report is its own issue and is announced
/// once, and a retried send is not announced again.
fn event(event_id: &str, plain: &[u8]) -> serde_json::Value {
    let summary: Summary = serde_json::from_slice(plain).unwrap_or_default();
    let word = |value: &Option<String>, allowed: &[&str]| match value.as_deref() {
        Some(value) if allowed.contains(&value) => value.to_owned(),
        _ => "unknown".to_owned(),
    };
    let yes_no = |value: bool| if value { "yes" } else { "no" };
    let build = word(&summary.build.source.kind, &["release", "commit", "local"]);
    let mut tags = serde_json::Map::new();
    let mut tag = |key: &str, value: String| tags.insert(key.to_owned(), value.into());
    tag("filed_by", word(&summary.origin.kind, &["cli", "agent"]));
    tag(
        "harness",
        summary
            .runtime
            .serving
            .as_ref()
            .and_then(|serving| serving.harness.clone())
            .filter(|harness| is_name(harness))
            .unwrap_or_else(|| "unknown".to_owned()),
    );
    tag("build", build.clone());
    tag("trajectory", yes_no(summary.entries() > 0).to_owned());
    tag("pseudonymized", yes_no(summary.origin.pseudonymized).to_owned());
    if let Some(hostname) = summary
        .runtime
        .serving
        .as_ref()
        .and_then(|serving| serving.hostname.clone())
        .filter(|hostname| is_hostname(hostname))
    {
        tag("hostname", hostname);
    }
    if let Some(report_id) = summary.report_id.filter(|id| uuid::Uuid::parse_str(id).is_ok()) {
        tag("report_id", report_id);
    }
    let mut event = serde_json::json!({
        "event_id": event_id,
        "platform": "other",
        "level": "info",
        "logger": CLIENT,
        "environment": build,
        "message": { "formatted": clipped(summary.message.as_deref().unwrap_or_default()) },
        "fingerprint": [event_id],
        "tags": tags,
        "sdk": {
            "name": CLIENT,
            "version": env!("CARGO_PKG_VERSION"),
            "settings": { "infer_ip": "never" },
        },
    });
    if let Some(version) = summary.build.version.filter(|version| is_version(version)) {
        event["release"] = format!("appa@{version}").into();
    }
    event
}

/// The message as the event carries it: whole, or cut at a character boundary with a note
/// that says where the rest is.
fn clipped(message: &str) -> String {
    if message.trim().is_empty() {
        return "(no message)".to_owned();
    }
    if message.len() <= MAX_EVENT_MESSAGE_BYTES {
        return message.to_owned();
    }
    let mut end = MAX_EVENT_MESSAGE_BYTES;
    while !message.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}… (cut here; the attached report has the whole message)",
        &message[..end]
    )
}

/// A harness as [`super::report::Harness`] spells one: lowercase letters, digits and hyphens.
fn is_name(text: &str) -> bool {
    (1..=super::report::HarnessName::MAX_LEN).contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

/// A public host name, short enough to be a tag: no URL, no credentials, no markup.
fn is_hostname(text: &str) -> bool {
    (1..=200).contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'))
}

/// A version as Cargo writes one.
fn is_version(text: &str) -> bool {
    (1..=64).contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'+'))
}

/// The few fields of a document the event repeats. Read back from the finished bytes rather
/// than passed alongside them, because the CLI holds a report only as the bytes the runtime
/// answered with. Lenient on purpose: a document this cannot read is still sent, under
/// labels that say `unknown`.
#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct Summary {
    report_id: Option<String>,
    message: Option<String>,
    origin: SummaryOrigin,
    build: SummaryBuild,
    runtime: SummaryRuntime,
    trajectory: SummaryEntries,
    subject: Option<SummaryEntries>,
}

impl Summary {
    /// How many facts and runtime events the report carries, its subject's included.
    fn entries(&self) -> usize {
        std::iter::once(&self.trajectory)
            .chain(&self.subject)
            .map(|section| section.facts.len() + section.runtime_events.len())
            .sum()
    }
}

#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct SummaryOrigin {
    kind: Option<String>,
    pseudonymized: bool,
}

#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct SummaryBuild {
    version: Option<String>,
    source: SummarySource,
}

#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct SummarySource {
    kind: Option<String>,
}

#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct SummaryRuntime {
    serving: Option<SummaryServing>,
}

#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct SummaryServing {
    harness: Option<String>,
    hostname: Option<String>,
}

/// Counted, never held: an entry is skipped as it is read.
#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct SummaryEntries {
    facts: Vec<serde::de::IgnoredAny>,
    runtime_events: Vec<serde::de::IgnoredAny>,
}

/// Reading an envelope back, for the tests here and in [`super::embedded`].
#[cfg(test)]
pub(crate) mod sent {
    /// What a receiver was sent: the request's headers and its body, split into the
    /// envelope's lines and payloads.
    pub(crate) struct Sent {
        pub(crate) headers: axum::http::HeaderMap,
        pub(crate) header: serde_json::Value,
        pub(crate) event: serde_json::Value,
        pub(crate) attachment_header: serde_json::Value,
        pub(crate) attachment: Vec<u8>,
    }

    /// Read an envelope the way a receiver does: a header line, then each item as a header
    /// line and exactly `length` bytes.
    pub(crate) fn read_envelope(headers: axum::http::HeaderMap, body: &[u8]) -> Sent {
        fn line(rest: &mut &[u8]) -> serde_json::Value {
            let end = rest.iter().position(|byte| *byte == b'\n').expect("a header line ends");
            let value = serde_json::from_slice(&rest[..end]).expect("a header line is JSON");
            *rest = &rest[end + 1..];
            value
        }
        fn payload(rest: &mut &[u8], header: &serde_json::Value) -> Vec<u8> {
            let length = header["length"].as_u64().expect("an item declares its length") as usize;
            let bytes = rest[..length].to_vec();
            assert_eq!(rest[length], b'\n', "a payload ends with a newline");
            *rest = &rest[length + 1..];
            bytes
        }
        let mut rest = body;
        let header = line(&mut rest);
        let event_header = line(&mut rest);
        assert_eq!(event_header["type"], "event");
        let event = serde_json::from_slice(&payload(&mut rest, &event_header)).expect("the event is JSON");
        let attachment_header = line(&mut rest);
        let attachment = payload(&mut rest, &attachment_header);
        assert!(rest.is_empty(), "nothing follows the attachment");
        Sent {
            headers,
            header,
            event,
            attachment_header,
            attachment,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::sent::read_envelope;
    use super::*;

    const DOCUMENT: &str = r#"{
        "schema": "openappa.yell.v1",
        "report_id": "0b0e3a52-6b5f-4d0e-9d57-0f1c8f5f8a11",
        "created_at": "2026-01-01T00:00:00Z",
        "origin": { "kind": "agent", "pseudonymized": false },
        "message": "The plan asks for an approval nobody can give\nSecond line",
        "build": { "version": "1.2.3", "source": { "kind": "release", "reference": "v1.2.3" }, "platform": { "os": "linux", "arch": "x86_64" } },
        "runtime": { "serving": { "harness": "claude-code", "hostname": "platform.example.com", "policy": null } },
        "trajectory": { "facts": [{ "kind": "ruling" }, { "kind": "remedy" }], "runtime_events": [] },
        "unclassified": []
    }"#;

    fn one_report() -> Finished {
        Finished::of(DOCUMENT.as_bytes().to_vec()).expect("the fixture fits")
    }

    type Requests = tokio::sync::mpsc::UnboundedReceiver<(String, axum::http::HeaderMap, axum::body::Bytes)>;

    /// A receiver on loopback that answers every request with `status` and hands the test
    /// what it was sent, so the send path is exercised against a real socket.
    async fn receiver_answering(status: u16) -> (Receiver, Requests) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let app = axum::Router::new().fallback(
            move |uri: axum::http::Uri, headers: axum::http::HeaderMap, body: axum::body::Bytes| async move {
                let _ = tx.send((uri.path().to_owned(), headers, body));
                (
                    axum::http::StatusCode::from_u16(status).expect("a status code"),
                    r#"{"id":"ignored"}"#,
                )
            },
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("loopback binds");
        let address = listener.local_addr().expect("the listener has an address");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let receiver =
            Receiver::parse(&format!("http://publickey@{address}/42")).expect("a loopback DSN is a receiver");
        (receiver, rx)
    }

    /// Sending actually builds a client, which this crate's `reqwest` refuses to do until a
    /// crypto provider is installed — TLS or not. Nothing else in this test module gets that
    /// far, so without this a `yell` that reached the send would panic in every build.
    ///
    /// Time is paused, so the two backoffs cost nothing and the three attempts are still made.
    #[tokio::test(start_paused = true)]
    async fn a_send_to_nothing_exhausts_its_attempts_rather_than_panicking() {
        let receiver = Receiver::parse("http://key@127.0.0.1:1/1").expect("loopback is a receiver");
        assert_eq!(
            send(&one_report(), &receiver).await,
            Err(SendFailure::Unreachable { attempts: 3 })
        );
    }

    /// The whole contract with the receiver in one request: where it goes, how it names the
    /// project, and that the attachment is the gzipped document byte for byte.
    #[tokio::test]
    async fn a_report_is_sent_as_one_event_with_the_document_attached() {
        let (receiver, mut requests) = receiver_answering(200).await;
        let report = one_report();
        let receipt = send(&report, &receiver).await.expect("the receiver accepts the report");
        let (path, headers, body) = requests.recv().await.expect("one request arrived");
        let sent = read_envelope(headers, &body);

        assert_eq!(path, "/api/42/envelope/");
        assert_eq!(sent.headers["content-type"], "application/x-sentry-envelope");
        assert_eq!(
            sent.headers["x-sentry-auth"].to_str().unwrap(),
            format!(
                "Sentry sentry_version=7, sentry_key=publickey, sentry_client=appa.yell/{}",
                env!("CARGO_PKG_VERSION")
            )
        );
        assert!(
            sent.headers.get("authorization").is_none(),
            "the key is not sent as credentials"
        );

        assert_eq!(receipt.receipt_id, event_id(&report.plain));
        assert_eq!(receipt.receipt_id.len(), 32);
        assert_eq!(sent.header, serde_json::json!({ "event_id": receipt.receipt_id }));
        assert_eq!(sent.event["event_id"], receipt.receipt_id);
        assert_eq!(
            sent.attachment_header,
            serde_json::json!({
                "type": "attachment",
                "length": report.gzipped.len(),
                "filename": "report.json.gz",
                "content_type": "application/gzip",
                "attachment_type": "event.attachment",
            })
        );
        assert_eq!(sent.attachment, report.gzipped);
        assert!(requests.try_recv().is_err(), "an accepted report is sent once");
    }

    /// The event repeats the message and the labels a report is sorted by, and each report
    /// is its own issue.
    #[test]
    fn the_event_repeats_the_message_and_the_reports_labels() {
        let event = event("abc", DOCUMENT.as_bytes());
        assert_eq!(
            event["message"]["formatted"],
            "The plan asks for an approval nobody can give\nSecond line"
        );
        assert_eq!(event["fingerprint"], serde_json::json!(["abc"]));
        assert_eq!(event["level"], "info");
        assert_eq!(event["release"], "appa@1.2.3");
        assert_eq!(event["environment"], "release");
        assert_eq!(
            event["tags"],
            serde_json::json!({
                "filed_by": "agent",
                "harness": "claude-code",
                "build": "release",
                "trajectory": "yes",
                "pseudonymized": "no",
                "hostname": "platform.example.com",
                "report_id": "0b0e3a52-6b5f-4d0e-9d57-0f1c8f5f8a11",
            })
        );
    }

    /// The transport adds nothing about the machine or the person: the event has exactly
    /// these fields, and tells Sentry not to keep the address the request came from.
    #[test]
    fn the_event_names_no_machine_and_no_person() {
        let event = event("abc", DOCUMENT.as_bytes());
        let mut fields: Vec<&str> = event.as_object().unwrap().keys().map(String::as_str).collect();
        fields.sort_unstable();
        assert_eq!(
            fields,
            [
                "environment",
                "event_id",
                "fingerprint",
                "level",
                "logger",
                "message",
                "platform",
                "release",
                "sdk",
                "tags"
            ]
        );
        assert_eq!(event["sdk"]["settings"]["infer_ip"], "never");
        for absent in ["user", "server_name", "contexts", "request", "extra", "breadcrumbs"] {
            assert!(event.get(absent).is_none(), "{absent}");
        }
    }

    /// Every field of a document is its sender's, so a label is one of the shapes it can take
    /// or it is `unknown`, and a document that is not one is still sent.
    #[test]
    fn a_label_the_document_does_not_spell_properly_reads_as_unknown() {
        let hostile = serde_json::json!({
            "report_id": "<!channel>",
            "message": "  ",
            "origin": { "kind": "<https://evil.example|click>" },
            "build": { "version": "1.0\nrelease: other", "source": { "kind": "Release" } },
            "runtime": { "serving": { "harness": "Claude Code", "hostname": "https://user:secret@evil.example/" } },
            "trajectory": { "omitted_reason": "runtime_unavailable" },
        });
        let event = event("abc", hostile.to_string().as_bytes());
        assert_eq!(
            event["tags"],
            serde_json::json!({
                "filed_by": "unknown",
                "harness": "unknown",
                "build": "unknown",
                "trajectory": "no",
                "pseudonymized": "no",
            })
        );
        assert_eq!(event["message"]["formatted"], "(no message)");
        assert!(event.get("release").is_none());

        let unreadable = super::event("abc", b"not a document");
        assert_eq!(unreadable["tags"]["harness"], "unknown");
        assert_eq!(unreadable["fingerprint"], serde_json::json!(["abc"]));
    }

    /// A subject's entries count as the report's, and a report on the rules alone has none.
    #[test]
    fn a_report_with_any_entry_is_labelled_as_carrying_a_trajectory() {
        let subject = serde_json::json!({
            "trajectory": { "omitted_reason": "not_requested" },
            "subject": { "facts": [], "runtime_events": [{}] },
        });
        assert_eq!(
            event("abc", subject.to_string().as_bytes())["tags"]["trajectory"],
            "yes"
        );
        let rules = serde_json::json!({ "trajectory": { "facts": [], "runtime_events": [] } });
        assert_eq!(event("abc", rules.to_string().as_bytes())["tags"]["trajectory"], "no");
    }

    /// The event's copy of a long message is cut where a character ends, and says so.
    #[test]
    fn a_long_message_is_cut_at_a_character_boundary() {
        let long = "é".repeat(MAX_EVENT_MESSAGE_BYTES);
        let document = serde_json::json!({ "message": long });
        let event = event("abc", document.to_string().as_bytes());
        let formatted = event["message"]["formatted"].as_str().unwrap();
        assert!(formatted.ends_with("the attached report has the whole message)"));
        assert!(formatted.len() < MAX_EVENT_MESSAGE_BYTES + 128);
    }

    /// The same document is the same event, so a retry or a second send of one report is
    /// one issue; a different document is a different one.
    #[test]
    fn the_event_id_is_the_documents_own() {
        assert_eq!(event_id(b"one"), event_id(b"one"));
        assert_ne!(event_id(b"one"), event_id(b"two"));
        assert!(event_id(b"one").bytes().all(|byte| byte.is_ascii_hexdigit()));
    }

    /// A server fault is worth another identical request; a rate limit and a refusal of
    /// these bytes are not, because neither changes while a person waits.
    #[tokio::test(start_paused = true)]
    async fn only_a_transient_refusal_is_retried() {
        for (status, attempts) in [(503, 3), (429, 1), (413, 1), (403, 1)] {
            let (receiver, mut requests) = receiver_answering(status).await;
            assert_eq!(
                send(&one_report(), &receiver).await,
                Err(SendFailure::Refused { status }),
                "{status}"
            );
            let mut seen = 0;
            while requests.try_recv().is_ok() {
                seen += 1;
            }
            assert_eq!(seen, attempts, "{status}");
        }
    }

    /// A report leaves this machine in the clear only to this machine. The override exists so
    /// a test can point at a local receiver, and it cannot downgrade a real send to plaintext.
    #[test]
    fn a_receiver_is_https_or_it_is_this_machine() {
        assert!(matches!(
            Receiver::parse("https://publickey@o1.ingest.example.io/42"),
            Some(Receiver::Secure(_))
        ));
        assert!(matches!(
            Receiver::parse("http://publickey@127.0.0.1:9099/42"),
            Some(Receiver::Loopback(_))
        ));
        assert!(matches!(
            Receiver::parse("http://publickey@[::1]:9099/42"),
            Some(Receiver::Loopback(_))
        ));
        for refused in [
            "http://publickey@o1.ingest.example.io/42",
            "http://publickey@localhost:9099/42",
            "ftp://publickey@o1.ingest.example.io/42",
            "publickey@o1.ingest.example.io/42",
            "",
        ] {
            assert_eq!(Receiver::parse(refused), None, "{refused}");
        }
    }

    /// A DSN names a project and its public key and nothing else. The key is sent as a
    /// header, so the request itself carries no credentials and reaches the host it reads as.
    #[test]
    fn a_receiver_is_a_dsn_with_a_public_key_and_a_project() {
        let Some(Receiver::Secure(Destination::Project(project))) =
            Receiver::parse("https://publickey@o1.ingest.example.io/prefix/42")
        else {
            panic!("a DSN under a path prefix is a receiver");
        };
        assert_eq!(project.key, "publickey");
        assert_eq!(
            project.envelope.as_str(),
            "https://o1.ingest.example.io/prefix/api/42/envelope/"
        );
        for refused in [
            // A receiver's URL is not a DSN: it names no key and no project.
            "https://yell.example.run.app/report",
            "https://o1.ingest.example.io/42",
            "https://publickey:secret@o1.ingest.example.io/42",
            "https://public key@o1.ingest.example.io/42",
            "https://publickey@o1.ingest.example.io/",
            "https://publickey@o1.ingest.example.io/project",
            "https://publickey@o1.ingest.example.io/42?x=1",
            "https://publickey@o1.ingest.example.io/42#x",
        ] {
            assert_eq!(Receiver::parse(refused), None, "{refused}");
        }
    }

    #[test]
    fn the_signature_covers_the_document_and_not_the_gzip() {
        let one = signature(b"{\"schema\":\"openappa.yell.v1\"}");
        let same = signature(b"{\"schema\":\"openappa.yell.v1\"}");
        let other = signature(b"{\"schema\":\"openappa.yell.v2\"}");
        assert_eq!(
            one,
            "v1=1d82b2edcbbe88cd999d6f8cdccff3814b3b64938142d1dc503b63323d506208"
        );
        assert_eq!(one, same);
        assert_ne!(one, other);
        assert!(one.starts_with("v1="), "{one}");
        assert_eq!(one.len(), "v1=".len() + 64);
    }

    /// The salt ships in the repository and is compiled in, so a build with an empty one would
    /// sign every report identically and the filter would stop filtering.
    #[test]
    fn the_salt_is_present() {
        assert!(!SALT.trim().is_empty());
    }

    /// A deployment's own receiver on loopback that answers every report with `body`.
    async fn endpoint_answering(body: &'static str) -> (Receiver, Requests) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let app = axum::Router::new().fallback(
            move |uri: axum::http::Uri, headers: axum::http::HeaderMap, sent: axum::body::Bytes| async move {
                let _ = tx.send((uri.path().to_owned(), headers, sent));
                ([(axum::http::header::CONTENT_TYPE, "application/json")], body)
            },
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("loopback binds");
        let address = listener.local_addr().expect("the listener has an address");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let receiver = Receiver::parse_endpoint(&format!("http://{address}/")).expect("loopback is a receiver");
        (receiver, rx)
    }

    /// A deployment that named a receiver of its own is still sent what that receiver
    /// reads: the gzipped document and its signature, answered with a receipt.
    #[tokio::test]
    async fn a_deployments_own_receiver_is_sent_the_signed_document() {
        let (receiver, mut requests) = endpoint_answering(r#"{"receipt_id":"r-1","duplicate":true}"#).await;
        let report = one_report();
        assert_eq!(
            send(&report, &receiver).await,
            Ok(Receipt {
                receipt_id: "r-1".to_string(),
                duplicate: true,
            })
        );
        let (path, headers, body) = requests.recv().await.expect("one request arrived");
        assert_eq!(path, "/");
        assert_eq!(headers["content-encoding"], "gzip");
        assert_eq!(headers["x-appa-signature"].to_str().unwrap(), signature(&report.plain));
        assert!(headers.get("x-sentry-auth").is_none());
        assert_eq!(body.as_ref(), report.gzipped.as_slice());
    }

    /// A receipt is two short strings. A receiver that answers with megabytes is broken or is
    /// not a receiver, and either way this process does not hold the answer to find out — nor
    /// does it retry, because the same bytes would come back.
    #[tokio::test]
    async fn a_receipt_larger_than_the_contract_is_refused_without_being_held() {
        let flood: &'static str =
            Box::leak(format!(r#"{{"receipt_id":"{}"}}"#, "x".repeat(MAX_RECEIPT_BYTES + 1)).into_boxed_str());
        let (receiver, _requests) = endpoint_answering(flood).await;
        assert_eq!(
            send(&one_report(), &receiver).await,
            Err(SendFailure::UnreadableReceipt)
        );
    }

    /// A URL that displays as one host and connects to another is not a destination anyone can
    /// consent to, so it is not a receiver at all.
    #[test]
    fn a_deployments_own_receiver_carries_no_credentials() {
        assert!(matches!(
            Receiver::parse_endpoint("https://yell.example.run.app/report"),
            Some(Receiver::Secure(Destination::Endpoint(_)))
        ));
        assert!(matches!(
            Receiver::parse_endpoint("http://127.0.0.1:9099/report"),
            Some(Receiver::Loopback(Destination::Endpoint(_)))
        ));
        for refused in [
            "https://approved.example@evil.example/report",
            "https://user:secret@yell.example.run.app/report",
            "http://user@127.0.0.1:9099/report",
            "http://yell.example.run.app",
            "http://localhost:9099",
        ] {
            assert_eq!(Receiver::parse_endpoint(refused), None, "{refused}");
        }
    }
}
