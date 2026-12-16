//! The rules, judged: a proposed call at one instant against the recorded calls. Pure, so the
//! instant is an argument and no rule reads a clock.

use jiff::Timestamp;
use serde_json::Value;

use crate::amount::Amount;
use crate::config::{Calendar, Check, Config, Matching, Window};
use crate::store::Call;

/// The first rule a proposed call violates.
#[derive(Debug, PartialEq, Eq)]
pub enum Violation {
    /// A rule over earlier calls, which records still on their way may yet satisfy.
    History(String),
    /// A rule over the call alone: its time, or an argument it cannot read. No record lifts it.
    Call(String),
}

pub fn judge<'a>(
    config: &'a Config,
    calls: &'a [Call],
    tool: &'a str,
    arguments: &'a Value,
    now: Timestamp,
) -> Result<(), Violation> {
    let counted = |of: &'a str, within: Window, matching: &'a Matching| {
        calls.iter().filter(move |call| {
            call.tool == of && now.duration_since(call.at) <= within.0 && matching.holds(arguments, &call.arguments)
        })
    };
    for rule in config.rules.iter().filter(|rule| rule.tool == tool) {
        match &rule.check {
            Check::Recency {
                after,
                within,
                matching,
            } => {
                if !counted(after, *within, matching).any(Call::succeeded) {
                    return Err(Violation::History(format!(
                        "{tool} needs a successful {after}{} within {within}",
                        matched(matching)
                    )));
                }
            }
            Check::Rate {
                at_most,
                within,
                matching,
            } => {
                let earlier = counted(tool, *within, matching).count() as u64;
                if earlier >= *at_most {
                    return Err(Violation::History(format!(
                        "{tool} ran {earlier} times{} within {within}, at most {at_most}",
                        matched(matching)
                    )));
                }
            }
            Check::Total {
                sum,
                at_most,
                within,
                matching,
            } => {
                // A negative amount adds nothing: a call never earns back what others spent.
                let unreadable = |whose: &str| format!("{tool}: {whose} `{sum}` argument is not a decimal amount");
                let mut total = Amount::of(arguments.get(sum).unwrap_or(&Value::Null))
                    .ok_or_else(|| Violation::Call(unreadable("the proposed call's")))?
                    .max(Amount::ZERO);
                for call in counted(tool, *within, matching) {
                    let amount = call
                        .arguments
                        .get(sum)
                        .and_then(Amount::of)
                        .ok_or_else(|| Violation::History(unreadable("an earlier call's")))?;
                    total = total
                        .checked_add(amount.max(Amount::ZERO))
                        .ok_or_else(|| Violation::History(format!("{tool}: the total of `{sum}` overflows")))?;
                }
                if total > *at_most {
                    return Err(Violation::History(format!(
                        "{tool}: `{sum}` would total {total}{} within {within}, at most {at_most}",
                        matched(matching)
                    )));
                }
            }
            Check::Calendar(calendar) => {
                if let Some(reason) = outside(calendar, now) {
                    return Err(Violation::Call(format!("{tool}: {reason}")));
                }
            }
        }
    }
    Ok(())
}

fn matched(matching: &Matching) -> &'static str {
    match matching.is_empty() {
        true => "",
        false => " with matching arguments",
    }
}

/// Why `now` falls outside the calendar, if it does.
fn outside(calendar: &Calendar, now: Timestamp) -> Option<String> {
    let local = now.to_zoned(calendar.zone.clone());
    let (date, time) = (local.date(), local.time());
    if let Some(weekdays) = &calendar.weekdays
        && !weekdays.contains(&local.weekday())
    {
        return Some(format!("{:?} is not a permitted weekday", local.weekday()));
    }
    if let Some((from, until)) = calendar.hours {
        let inside = match from < until {
            true => from <= time && time < until,
            false => from <= time || time < until,
        };
        if !inside {
            return Some(format!("{time} is outside {from}–{until}"));
        }
    }
    if calendar.first_date.is_some_and(|first| date < first) || calendar.last_date.is_some_and(|last| date > last) {
        return Some(format!("{date} is outside the permitted dates"));
    }
    if calendar.except_dates.contains(&date) {
        return Some(format!("{date} is an excepted date"));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Outcome, State};
    use serde_json::json;
    use std::path::Path;

    fn config(text: &str) -> Config {
        Config::parse(&format!("store = \"unused.json\"\n{text}"), Path::new(".")).unwrap()
    }

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    fn call(tool: &str, arguments: Value, when: &str, outcome: Option<Outcome>) -> Call {
        Call {
            tool: tool.to_string(),
            arguments,
            at: at(when),
            state: match outcome {
                None => State::Annotated,
                Some(outcome) => State::Ended {
                    dispatch: format!("d-{when}"),
                    outcome,
                },
            },
        }
    }

    /// The window counts back from the proposal, both ends inclusive; only a success of the
    /// named tool counts, and only with the matched argument equal.
    #[test]
    fn recency_needs_a_matching_success_inside_the_window() {
        let config = config(
            "[[recency]]\ntool = \"deploy\"\nafter = \"backup\"\nwithin = \"1h\"\nmatch = { env = \"target\" }\n",
        );
        let now = at("2026-11-11T12:00:00Z");
        let prod = json!({ "env": "prod" });
        let judged = |calls: &[Call]| judge(&config, calls, "deploy", &prod, now).is_ok();
        let backup = |target: &str, when: &str, outcome: Outcome| {
            call("backup", json!({ "target": target }), when, Some(outcome))
        };

        assert!(
            judged(&[backup("prod", "2026-11-11T11:00:00Z", Outcome::Success)]),
            "exactly one hour ago"
        );
        assert!(
            !judged(&[backup("prod", "2026-11-11T10:59:59Z", Outcome::Success)]),
            "a second too old"
        );
        assert!(
            !judged(&[backup("staging", "2026-11-11T11:30:00Z", Outcome::Success)]),
            "another environment"
        );
        assert!(
            !judged(&[backup("prod", "2026-11-11T11:30:00Z", Outcome::Failure)]),
            "a failed backup"
        );
        assert!(!judged(&[backup(
            "prod",
            "2026-11-11T11:30:00Z",
            Outcome::Indeterminate
        )]));
        assert!(
            !judged(&[call(
                "backup",
                json!({ "target": "prod" }),
                "2026-11-11T11:30:00Z",
                None
            )]),
            "still running"
        );
        assert!(
            !judged(&[call(
                "deploy",
                json!({ "env": "prod" }),
                "2026-11-11T11:30:00Z",
                Some(Outcome::Success)
            )]),
            "a success of another tool"
        );
    }

    /// Every call inside the window counts, whatever its outcome, and an annotated call not
    /// yet released counts too: at most two means the third is blocked.
    #[test]
    fn rate_counts_every_earlier_call_in_the_window_per_matched_argument() {
        let config = config("[[rate]]\ntool = \"deploy\"\nat_most = 2\nwithin = \"1h\"\nmatch = { env = \"env\" }\n");
        let now = at("2026-11-11T12:00:00Z");
        let deploy =
            |env: &str, when: &str, outcome: Option<Outcome>| call("deploy", json!({ "env": env }), when, outcome);
        let earlier = [
            deploy("prod", "2026-11-11T11:10:00Z", Some(Outcome::Failure)),
            deploy("prod", "2026-11-11T11:50:00Z", None),
            deploy("staging", "2026-11-11T11:55:00Z", Some(Outcome::Success)),
            deploy("prod", "2026-11-11T10:59:00Z", Some(Outcome::Success)),
        ];
        assert!(matches!(
            judge(&config, &earlier, "deploy", &json!({ "env": "prod" }), now),
            Err(Violation::History(_))
        ));
        assert!(judge(&config, &earlier, "deploy", &json!({ "env": "staging" }), now).is_ok());
        assert!(judge(&config, &earlier[1..], "deploy", &json!({ "env": "prod" }), now).is_ok());
    }

    /// The proposed amount counts, the cap is inclusive and exact in decimal, and a refund
    /// earns nothing back.
    #[test]
    fn a_total_includes_the_proposed_amount_and_ignores_refunds() {
        let config = config("[[total]]\ntool = \"pay\"\nsum = \"amount\"\nat_most = 0.3\nwithin = \"1d\"\n");
        let now = at("2026-11-11T12:00:00Z");
        let pay = |amount: Value, when: &str| call("pay", json!({ "amount": amount }), when, Some(Outcome::Success));
        let earlier = [
            pay(json!(0.1), "2026-11-11T09:00:00Z"),
            pay(json!("0.1"), "2026-11-10T12:00:00Z"),
        ];
        let judged =
            |calls: &[Call], amount: Value| judge(&config, calls, "pay", &json!({ "amount": amount }), now).is_ok();

        assert!(judged(&earlier, json!(0.1)), "0.1 + 0.1 + 0.1 is exactly the cap");
        assert!(!judged(&earlier, json!(0.11)));
        assert!(!judged(
            &[pay(json!(-5), "2026-11-11T11:00:00Z"), earlier[0].clone()],
            json!(0.25)
        ));
        assert!(judged(&earlier[..1], json!(0.2)), "the day-old spend has aged out");
        let unreadable = |amount: Value| judge(&config, &[], "pay", &json!({ "amount": amount }), now);
        assert!(
            matches!(unreadable(json!("lots")), Err(Violation::Call(_))),
            "no record lifts it"
        );
        assert!(matches!(unreadable(Value::Null), Err(Violation::Call(_))));
    }

    /// Business hours in a zone with daylight saving: 08:30 UTC in summer is 09:30 in London,
    /// in winter 08:30. A range whose end comes first wraps past midnight.
    #[test]
    fn a_calendar_judges_local_time_in_its_zone() {
        let config = config(
            "[[calendar]]\ntool = \"deploy\"\nzone = \"Europe/London\"\nweekdays = [\"mon\", \"tue\", \"wed\", \"thu\", \"fri\"]\nfrom = \"09:00\"\nuntil = \"17:00\"\nexcept_dates = [\"2026-12-25\"]\n\n[[calendar]]\ntool = \"batch\"\nfrom = \"22:00\"\nuntil = \"06:00\"\nlast_date = \"2026-12-31\"\n",
        );
        let judged = |tool: &str, when: &str| judge(&config, &[], tool, &json!({}), at(when)).is_ok();
        assert!(
            judged("deploy", "2026-07-01T08:30:00Z"),
            "a summer Wednesday, 09:30 BST"
        );
        assert!(
            !judged("deploy", "2026-11-11T08:30:00Z"),
            "a winter Wednesday, 08:30 GMT"
        );
        assert!(!judged("deploy", "2026-11-14T12:00:00Z"), "a Saturday");
        assert!(!judged("deploy", "2026-12-25T12:00:00Z"), "an excepted Friday");
        assert!(!judged("deploy", "2026-11-11T17:00:00Z"), "until is exclusive");
        assert!(judged("batch", "2026-11-11T23:00:00Z"));
        assert!(judged("batch", "2026-11-12T05:59:59Z"));
        assert!(!judged("batch", "2026-11-12T06:00:00Z"));
        assert!(!judged("batch", "2027-01-01T23:00:00Z"), "after the last date");
    }
}
