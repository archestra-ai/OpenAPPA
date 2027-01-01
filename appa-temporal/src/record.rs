//! The recorder: one delivery of dispatch records in, the store updated. A release binds the
//! annotated call to its dispatch, an outcome ends it, and a batch that did not release a
//! call removes it. Only calls of a tool some rule counts are kept.

use jiff::Timestamp;
use serde_json::{Value, json};

use crate::config::Config;
use crate::store::{Call, Locked, Outcome, State};

pub fn record(config: &Config, delivery: &Value) -> Result<Value, String> {
    if delivery["kind"] != "recorder" {
        return Err("the temporal plugin records recorder deliveries only".to_string());
    }
    let records = delivery["records"].as_array().ok_or("a delivery carries its records")?;
    let mut locked = Locked::open(&config.store)?;
    let store = &mut locked.store;
    for record in records {
        let evidence = record["evidence"].as_str();
        match record["record"].as_str() {
            Some("released") => {
                let dispatch = record["dispatch"].as_str().ok_or("a release names its dispatch")?;
                let tool = record["tool"].as_str().ok_or("a release names its tool")?;
                if !config.counts(tool) || !store.dispatches.insert(dispatch.to_string()) {
                    continue;
                }
                let state = State::Released {
                    dispatch: dispatch.to_string(),
                };
                match evidence.and_then(|evidence| store.annotated(tool, evidence)) {
                    Some(at) => store.calls[at].state = state,
                    // A release the store holds no annotation for: one this plugin did not
                    // annotate takes its arrival as its time; one it did keeps its own.
                    None => store.calls.push(Call {
                        tool: tool.to_string(),
                        arguments: record["arguments"].clone(),
                        at: evidence
                            .and_then(|evidence| evidence.parse().ok())
                            .unwrap_or_else(Timestamp::now),
                        state,
                    }),
                }
            }
            Some("outcome") => {
                let dispatch = record["dispatch"].as_str().ok_or("an outcome names its dispatch")?;
                let outcome = match record["outcome"].as_str() {
                    Some("success") => Outcome::Success,
                    Some("failure") => Outcome::Failure,
                    Some("indeterminate") => Outcome::Indeterminate,
                    _ => return Err("an outcome is success, failure, or indeterminate".to_string()),
                };
                let released =
                    |call: &&mut Call| matches!(&call.state, State::Released { dispatch: held } if held == dispatch);
                if let Some(call) = store.calls.iter_mut().find(released) {
                    call.state = State::Ended {
                        dispatch: dispatch.to_string(),
                        outcome,
                    };
                }
            }
            Some("unreleased") => {
                let tool = record["tool"].as_str().ok_or("an unreleased record names its tool")?;
                if let Some(at) = evidence.and_then(|evidence| store.annotated(tool, evidence)) {
                    store.calls.remove(at);
                }
            }
            _ => return Err("a record is released, outcome, or unreleased".to_string()),
        }
    }
    store.prune(config.horizon(), Timestamp::now());
    locked.save()?;
    Ok(json!({ "version": 1, "answer": {} }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;
    use jiff::SignedDuration;

    /// Delivery is at least once and a restarted runtime delivers every family from its start.
    /// Each record changes the store once, a refusal removes only the proposal it refused, and
    /// a release that arrives after its call left the store keeps the call's own time.
    #[test]
    fn records_delivered_again_or_late_change_the_store_once_and_keep_their_time() {
        let dir = std::env::temp_dir().join(format!("appa-temporal-record-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let config = Config::parse(
            "store = \"store.json\"\n[[rate]]\ntool = \"deploy\"\nat_most = 5\nwithin = \"1h\"\n[[recency]]\ntool = \"deploy\"\nafter = \"backup\"\nwithin = \"1h\"\n",
            &dir,
        )
        .unwrap();
        let now = Timestamp::now();
        let (first, second) = (now - SignedDuration::from_secs(2), now - SignedDuration::from_secs(1));
        let arguments = json!({ "env": "prod" });
        let mut locked = Locked::open(&config.store).unwrap();
        for at in [first, second] {
            locked.store.calls.push(Call {
                tool: "deploy".to_string(),
                arguments: arguments.clone(),
                at,
                state: State::Annotated,
            });
        }
        locked.save().unwrap();
        let deliver = |records: Value| record(&config, &json!({ "kind": "recorder", "records": records })).unwrap();
        let held = || -> Store { Locked::open(&config.store).unwrap().store };

        let refusal = json!([{ "record": "unreleased", "trajectory": "t", "batch": "b2",
            "tool": "deploy", "arguments": arguments, "evidence": second.to_string() }]);
        let run = json!([
            { "record": "released", "dispatch": "d1", "tool": "deploy", "arguments": arguments,
              "label": {}, "evidence": first.to_string() },
            { "record": "outcome", "dispatch": "d1", "outcome": "success" },
            { "record": "released", "dispatch": "d2", "tool": "backup", "arguments": arguments,
              "label": {}, "evidence": null },
            { "record": "outcome", "dispatch": "d2", "outcome": "success" },
            { "record": "released", "dispatch": "d3", "tool": "backup", "arguments": arguments,
              "label": {}, "evidence": (now - SignedDuration::from_hours(2)).to_string() },
            { "record": "released", "dispatch": "d4", "tool": "other", "arguments": arguments,
              "label": {}, "evidence": null },
        ]);
        deliver(refusal.clone());
        let left: Vec<Timestamp> = held().calls.iter().map(|call| call.at).collect();
        assert_eq!(left, [first], "the refusal removed the identical proposal it refused");
        deliver(run.clone());
        deliver(refusal);
        deliver(run);

        let store = held();
        let _ = std::fs::remove_dir_all(&dir);
        let calls: Vec<(&str, Timestamp, bool)> = store
            .calls
            .iter()
            .map(|call| (call.tool.as_str(), call.at, call.succeeded()))
            .collect();
        assert_eq!(calls.len(), 2, "{calls:?}");
        assert_eq!(
            calls[0],
            ("deploy", first, true),
            "the refusal removed the second deploy only"
        );
        assert_eq!(
            (calls[1].0, calls[1].2),
            ("backup", true),
            "recorded once, at its arrival"
        );
        assert!(calls[1].1 >= now);
    }
}
