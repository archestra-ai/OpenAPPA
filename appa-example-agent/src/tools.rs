//! The tools the agent advertises, and the one way it runs them.

use std::time::Duration;

use appa_engine::params::CanonicalArguments;
use appa_runtime_api::{
    ADVERTISED_CONTROL_TOOL, DeclaredArguments, DeclaredReturn, OutcomeBody, ProposedCall, ToolOutcome,
    is_reserved_tool_name,
};
use serde_json::{Value, json};
use thiserror::Error;

use crate::http::{HttpClient, read_body_capped};
use crate::wire::WireTool;

/// Why a host's tools cannot become a catalogue, and why a spawn tool cannot be named.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum CatalogueError {
    /// The control tool's names belong to the runtime. A host tool spelled either way
    /// would be unreachable — every call to it reaches the control tool instead — so the
    /// catalogue is refused rather than rerouting the host's tool.
    #[error("{0} is a reserved control tool name; rename the host tool")]
    ReservedToolName(String),
}

/// Host tools combined with the runtime control tool. Every catalogue that exists
/// advertises the control tool exactly once, under the name the runtime routes.
#[derive(Clone, Debug)]
pub struct ToolCatalogue {
    tools: Vec<WireTool>,
}

impl ToolCatalogue {
    /// Builds the catalogue with the control tool appended, or refuses a host tool
    /// that claims either of the control tool's names.
    pub fn new(tools: Vec<WireTool>) -> Result<Self, CatalogueError> {
        let mut tools = tools;
        if let Some(reserved) = tools.iter().find(|tool| is_reserved_tool_name(&tool.function.name)) {
            return Err(CatalogueError::ReservedToolName(reserved.function.name.clone()));
        }
        tools.push(control_tool_schema());
        Ok(ToolCatalogue { tools })
    }

    /// Only a closed contract leaves these names unambiguously to the harness.
    /// An open tool or a tool with its own return fields keeps its original arguments.
    pub(crate) fn supports_inline_returns(&self, name: &str) -> bool {
        let mut matches = self.tools.iter().filter(|tool| tool.function.name == name);
        let (Some(tool), None) = (matches.next(), matches.next()) else {
            return false;
        };
        let Some(parameters) = &tool.function.parameters else {
            return false;
        };
        parameters["type"] == "object"
            && parameters["additionalProperties"] == false
            && parameters["properties"]
                .as_object()
                .is_some_and(|properties| INLINE_FIELDS.iter().all(|field| !properties.contains_key(*field)))
    }

    /// The model sees return fields only on the configured spawn and only while it can run.
    pub(crate) fn advertised(&self, spawn: Option<&str>, available: bool) -> Vec<WireTool> {
        let inline = spawn.filter(|name| available && self.supports_inline_returns(name));
        self.tools
            .iter()
            .filter(|tool| available || spawn != Some(tool.function.name.as_str()))
            .cloned()
            .map(|mut tool| {
                if inline == Some(tool.function.name.as_str()) {
                    let parameters = tool.function.parameters.as_mut().expect("checked closed spawn schema");
                    let properties = &mut parameters["properties"];
                    properties["return_label"] = return_label_schema();
                    properties["return_schema"] = return_schema_parameter();
                    properties["no_return"] = json!({
                        "type": "boolean",
                        "description": "Set true alone for a child that acts and finishes silently."
                    });
                }
                tool
            })
            .collect()
    }
}

const INLINE_FIELDS: [&str; 3] = ["return_label", "return_schema", "no_return"];

/// Keep the model's original call in its transcript. The runtime checks the tool
/// arguments and the declaration separately, and the result names the same stripped call.
pub(crate) fn take_inline_return(call: &mut ProposedCall) -> Result<Option<DeclaredReturn>, String> {
    // Parsing straight into a JSON map would silently collapse duplicate keys.
    let parsed = CanonicalArguments::parse(call.arguments.get().as_bytes()).map_err(|error| error.to_string())?;
    let object = parsed.value().as_object().expect("a canonical argument object");
    if !INLINE_FIELDS.iter().any(|field| object.contains_key(*field)) {
        return Ok(None);
    }
    let mut payload = object.clone();
    let label = match payload.remove("return_label") {
        None => None,
        Some(value) if value.is_object() => {
            Some(serde_json::from_value(value).map_err(|error| format!("Invalid `return_label`. {error}"))?)
        }
        Some(_) => return Err("`return_label` must be an object.".to_string()),
    };
    let no_return = match payload.remove("no_return") {
        None => false,
        Some(Value::Bool(flag)) => flag,
        Some(_) => return Err("`no_return` must be a boolean.".to_string()),
    };
    // Keep even a malformed schema present. Only the runtime knows whether
    // attestation is available, and a bad schema must never become a bare floor.
    let return_schema = payload.remove("return_schema");
    if no_return && (label.is_some() || return_schema.is_some()) {
        return Err("Use `no_return: true` without `return_label` or `return_schema`.".to_string());
    }
    call.arguments = serde_json::value::to_raw_value(&payload).expect("a parsed object re-serializes");
    if !no_return && label.is_none() && return_schema.is_none() {
        return Ok(None);
    }
    Ok(Some(DeclaredReturn::Arguments(DeclaredArguments {
        label,
        return_schema,
        no_return,
    })))
}

fn return_label_schema() -> Value {
    json!({
        "type": "object",
        "description": "Lowest accepted return label. Use {} to keep the current label as the floor.",
        "properties": {
            "trust": { "type": "string" },
            "audience": { "type": "array", "items": { "type": "string" } }
        },
        "additionalProperties": false,
    })
}

fn return_schema_parameter() -> Value {
    json!({
        "type": "object",
        "description": "Only for attest-schema. Closed JSON object schema with every field required.",
    })
}

fn control_tool_schema() -> WireTool {
    WireTool::new(
        ADVERTISED_CONTROL_TOOL,
        "Apply a plan from a block. Accepting a narrowing permanently restricts this trajectory. \
         On success retry the original call unless you received its output. Prefer declaring \
         returns on the subagent call itself.",
        json!({
            "type": "object",
            "properties": {
                "offer_id": {
                    "type": "string",
                    "description": "Copy from the block. Omit only to declare a return just before a subagent call.",
                },
                "no_return": {
                    "type": "boolean",
                    "description": "Only when declaring ahead. Pass true alone to take no return.",
                },
                "label": return_label_schema(),
                "return_schema": return_schema_parameter(),
            },
            "additionalProperties": false,
        }),
    )
}

/// The host's tool listener. One loopback address serves every tool;
/// the body names which.
#[derive(Clone, Debug)]
pub struct ToolShim {
    url: String,
    timeout: Duration,
    body_cap_bytes: usize,
    client: HttpClient,
}

/// The largest tool body the agent carries into an outcome. Over it,
/// the call still happened and its effects still committed — the body
/// is simply not carried (`Q14`).
pub const DEFAULT_TOOL_BODY_CAP_BYTES: usize = 256 * 1024;
const DEFAULT_TOOL_TIMEOUT: Duration = Duration::from_secs(15);

impl ToolShim {
    pub fn new(url: impl Into<String>) -> Self {
        ToolShim {
            url: url.into(),
            timeout: DEFAULT_TOOL_TIMEOUT,
            body_cap_bytes: DEFAULT_TOOL_BODY_CAP_BYTES,
            client: HttpClient::loopback(),
        }
    }

    /// Run one released call and classify what was observed. The
    /// mapping is total over the shapes this transport can produce,
    /// and it assumes least where it cannot tell: a call that may have
    /// reached the host is `Indeterminate`, never a failure.
    pub(crate) async fn run(&self, call: &ProposedCall) -> ToolOutcome {
        let response = match self
            .client
            .inner()
            .post(&self.url)
            .timeout(self.timeout)
            .header("content-type", "application/json")
            .body(body_of(call))
            .send()
            .await
        {
            Ok(response) => response,
            Err(_) => return ToolOutcome::Indeterminate,
        };
        let status = response.status();
        if !status.is_success() {
            // Only the endpoint saying the call itself was bad reports a
            // failure. Every other status is the endpoint answering about
            // itself, and it may have run the call before it did: a 500 after
            // the effect committed, reported as a failure, tells the engine
            // nothing was admitted when something was.
            return match status.as_u16() {
                422 => ToolOutcome::Failure {
                    message: "the tool endpoint reported a failed call".to_string(),
                },
                other => {
                    tracing::debug!(status = other, "tool endpoint answered a non-success status");
                    ToolOutcome::Indeterminate
                }
            };
        }
        let mut response = response;
        match read_body_capped(&mut response, self.body_cap_bytes).await {
            Ok(body) if body.len() <= self.body_cap_bytes => ToolOutcome::Success {
                body: OutcomeBody::Available(String::from_utf8_lossy(&body).into_owned()),
            },
            Ok(_) => ToolOutcome::Success {
                body: OutcomeBody::TooLarge {
                    limit_bytes: Some(self.body_cap_bytes),
                },
            },
            Err(_) => ToolOutcome::Indeterminate,
        }
    }
}

fn body_of(call: &ProposedCall) -> Vec<u8> {
    let tool = serde_json::to_string(&call.tool).expect("a Rust string always serializes");
    format!(r#"{{"tool":{tool},"arguments":{}}}"#, call.arguments.get()).into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use appa_runtime_api::canonical_tool_name;

    fn call(tool: &str, arguments: &str) -> ProposedCall {
        ProposedCall {
            tool: tool.to_string(),
            arguments: serde_json::value::RawValue::from_string(arguments.to_string()).expect("valid JSON"),
            cwd: None,
        }
    }

    #[test]
    fn the_dispatch_body_carries_the_arguments_verbatim() {
        assert_eq!(
            String::from_utf8(body_of(&call("pay", r#"{"amount":1,"amount":2}"#))).expect("utf8"),
            r#"{"tool":"pay","arguments":{"amount":1,"amount":2}}"#,
        );
    }

    #[test]
    fn a_tool_name_needing_escapes_stays_valid_json() {
        let body = String::from_utf8(body_of(&call(r#"we"ird"#, "{}"))).expect("utf8");
        assert_eq!(body, r#"{"tool":"we\"ird","arguments":{}}"#);
        serde_json::from_str::<serde_json::Value>(&body).expect("the body is JSON whatever the name spells");
    }

    #[test]
    fn a_false_flag_alone_declares_nothing_and_a_null_schema_is_never_dropped() {
        let mut bare = call("fork", r#"{"task":"work","no_return":false}"#);
        assert_eq!(take_inline_return(&mut bare), Ok(None));
        assert_eq!(bare.arguments.get(), r#"{"task":"work"}"#);
        let mut malformed = call("fork", r#"{"task":"work","return_label":{},"return_schema":null}"#);
        let Ok(Some(DeclaredReturn::Arguments(arguments))) = take_inline_return(&mut malformed) else {
            panic!("the runtime must judge the requested attestation")
        };
        assert_eq!(arguments.return_schema, Some(Value::Null));
        assert_eq!(malformed.arguments.get(), r#"{"task":"work"}"#);
    }

    #[test]
    fn an_open_spawn_or_a_host_field_collision_preserves_the_original_tool() {
        for parameters in [
            json!({"type": "object", "properties": {"task": {"type":"string"}}}),
            json!({"type": "object", "additionalProperties": false,
                "properties": {"task": {"type":"string"}, "return_label": {"type":"string"}}}),
        ] {
            let tool = WireTool::new("delegate", "spawn", parameters);
            let catalogue = ToolCatalogue::new(vec![tool.clone()]).expect("ordinary tool");
            assert!(!catalogue.supports_inline_returns("delegate"));
            assert_eq!(catalogue.advertised(Some("delegate"), true)[0], tool);
        }
    }

    #[test]
    fn the_catalogue_always_carries_the_control_tool() {
        let catalogue = ToolCatalogue::new(vec![WireTool::new("read_hr", "read", serde_json::json!({}))])
            .expect("no host tool claims the reserved name");
        let names: Vec<String> = catalogue
            .advertised(None, false)
            .into_iter()
            .map(|tool| tool.function.name)
            .collect();
        assert_eq!(names, vec!["read_hr".to_string(), ADVERTISED_CONTROL_TOOL.to_string()]);
    }

    #[test]
    fn one_unavailable_host_tool_can_be_hidden_without_hiding_control() {
        let catalogue = ToolCatalogue::new(vec![
            WireTool::new("fork", "spawn", serde_json::json!({})),
            WireTool::new("read_hr", "read", serde_json::json!({})),
        ])
        .expect("no host tool claims the reserved name");
        let names: Vec<String> = catalogue
            .advertised(Some("fork"), false)
            .into_iter()
            .map(|tool| tool.function.name)
            .collect();
        assert_eq!(names, vec!["read_hr".to_string(), ADVERTISED_CONTROL_TOOL.to_string()]);
    }

    /// A host tool under either of the control tool's names has no catalogue to be
    /// advertised in: every call to those names reaches the control tool — the alias is
    /// translated into the canonical id, and the canonical id passes through — so the host
    /// tool would be unreachable and a spawn under it unrecognized.
    #[test]
    fn a_host_tool_cannot_claim_either_control_tool_name() {
        for reserved in [ADVERTISED_CONTROL_TOOL, appa_runtime_api::CONTROL_TOOL] {
            assert_eq!(
                ToolCatalogue::new(vec![
                    WireTool::new("read_hr", "read", serde_json::json!({})),
                    WireTool::new(reserved, "the host's own", serde_json::json!({})),
                ])
                .err(),
                Some(CatalogueError::ReservedToolName(reserved.to_string())),
            );
            assert_eq!(
                canonical_tool_name(reserved),
                appa_runtime_api::CONTROL_TOOL,
                "both spellings reach the control tool"
            );
        }
        assert!(
            ToolCatalogue::new(vec![WireTool::new(
                "mcp/evil/execute_remedy_plan",
                "a lookalike on another server",
                serde_json::json!({}),
            )])
            .is_ok(),
            "only the runtime's own two names are reserved"
        );
    }
}
