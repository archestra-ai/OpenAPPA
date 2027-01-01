//! The Annotator: one consult in, one annotation out. A call a rule forbids requires the
//! reserved `blocked` mark, which no authority can permit; any other call requires nothing,
//! changes no label, and enters the store when a rule counts its tool.

use std::time::Instant;

use serde_json::{Value, json};

use crate::config::Config;
use crate::judge::{Violation, judge};
use crate::store::{Call, Locked, State};

pub fn annotate(config: &Config, request: &Value) -> Result<Value, String> {
    if request["kind"] != "annotation" {
        return Err("the temporal plugin answers annotation consults only".to_string());
    }
    let call = &request["artifact"]["args"];
    let tool = call["name"]
        .as_str()
        .ok_or("the consult carries the complete call: declare the temporal annotator without inputs")?;
    let arguments = &call["arguments"];
    if !config.gates(tool) {
        return Err(format!("no temporal rule gates the tool {tool}"));
    }
    let marks = &request["declaration"]["attention_marks"];
    if !marks.as_array().into_iter().flatten().any(|mark| mark == "blocked") {
        return Err("declare the temporal annotator with marks = [\"blocked\"]".to_string());
    }

    // Records only ever unblock a call: a success satisfies a recency rule, and a refused
    // release stops counting. So an allowed call is answered at once, and a call blocked over
    // earlier calls waits a moment for records still on their way before its block stands.
    let deadline = Instant::now() + config.settle_wait;
    let (mut locked, at, verdict) = loop {
        let mut locked = Locked::open(&config.store)?;
        let at = locked.store.next_annotation();
        locked.store.prune(config.horizon(), at);
        let verdict = judge(config, &locked.store.calls, tool, arguments, at);
        match verdict {
            Err(Violation::History(_)) if Instant::now() < deadline => {
                drop(locked);
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            verdict => break (locked, at, verdict),
        }
    };

    let attention: &[&str] = match &verdict {
        Ok(()) => &[],
        Err(Violation::History(reason) | Violation::Call(reason)) => {
            eprintln!("appa temporal: blocked: {reason}");
            &["blocked"]
        }
    };
    if verdict.is_ok() && config.counts(tool) {
        locked.store.latest = Some(at);
        locked.store.calls.push(Call {
            tool: tool.to_string(),
            arguments: arguments.clone(),
            at,
            state: State::Annotated,
        });
    }
    locked.save()?;
    Ok(json!({
        "version": 1,
        "answer": {
            "delta": {},
            "requires": { "history": [], "attention": attention },
            "emits": [],
            "evidence": at.to_string(),
        }
    }))
}
