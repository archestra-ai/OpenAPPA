//! The plugin's configuration: where its store lives, how long a blocked call waits for
//! earlier calls' records, and the rules. The policy routes a tool to the plugin and never
//! names a rule; the rules live here and nowhere else.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use jiff::civil::{Date, Time, Weekday};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Span, SpanRelativeTo};
use serde::Deserialize;

use crate::amount::Amount;

#[derive(Debug)]
pub struct Config {
    pub store: PathBuf,
    /// How long a blocked call waits for earlier calls' records before its block stands.
    pub settle_wait: Duration,
    pub rules: Vec<Rule>,
}

/// One rule: the tool whose calls it gates, and the check each call of it must pass.
#[derive(Debug)]
pub struct Rule {
    pub tool: String,
    pub check: Check,
}

#[derive(Debug)]
pub enum Check {
    /// A call needs a successful call of `after` within the window.
    Recency {
        after: String,
        within: Window,
        matching: Matching,
    },
    /// At most `at_most` calls of the tool within the window, this one included.
    Rate {
        at_most: u64,
        within: Window,
        matching: Matching,
    },
    /// The sum of the `sum` argument over the tool's calls within the window, this one
    /// included, stays at most `at_most`.
    Total {
        sum: String,
        at_most: Amount,
        within: Window,
        matching: Matching,
    },
    /// The call's time, in the calendar's zone, falls inside the calendar.
    Calendar(Calendar),
}

/// How far back a rule reads: a positive duration, written as a jiff span such as `"90s"`,
/// `"1h"` or `"7d"`, with a day of 24 hours.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(try_from = "String")]
pub struct Window(pub SignedDuration);

impl TryFrom<String> for Window {
    type Error = String;

    fn try_from(text: String) -> Result<Window, String> {
        let span: Span = text.parse().map_err(|error| format!("window {text:?}: {error}"))?;
        let duration = span
            .to_duration(SpanRelativeTo::days_are_24_hours())
            .map_err(|error| format!("window {text:?}: {error}"))?;
        match duration.is_positive() {
            true => Ok(Window(duration)),
            false => Err(format!("window {text:?} is not positive")),
        }
    }
}

impl std::fmt::Display for Window {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{:#}", self.0)
    }
}

/// The arguments an earlier call must share with the proposed one to count: each key names
/// an argument of the proposed call, its value the argument of the earlier call that must
/// equal it. An argument absent from both is equal.
#[derive(Debug, Default, Deserialize)]
pub struct Matching(BTreeMap<String, String>);

impl Matching {
    pub fn holds(&self, proposed: &serde_json::Value, earlier: &serde_json::Value) -> bool {
        self.0
            .iter()
            .all(|(mine, theirs)| proposed.get(mine) == earlier.get(theirs))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[derive(Debug)]
pub struct Calendar {
    pub zone: TimeZone,
    pub weekdays: Option<Vec<Weekday>>,
    /// From inclusive, until exclusive. An `until` at or before `from` wraps past midnight.
    pub hours: Option<(Time, Time)>,
    pub first_date: Option<Date>,
    pub last_date: Option<Date>,
    pub except_dates: Vec<Date>,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Day {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

impl From<Day> for Weekday {
    fn from(day: Day) -> Weekday {
        match day {
            Day::Mon => Weekday::Monday,
            Day::Tue => Weekday::Tuesday,
            Day::Wed => Weekday::Wednesday,
            Day::Thu => Weekday::Thursday,
            Day::Fri => Weekday::Friday,
            Day::Sat => Weekday::Saturday,
            Day::Sun => Weekday::Sunday,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    #[serde(default)]
    store: Option<PathBuf>,
    #[serde(default)]
    settle_wait_ms: Option<u64>,
    #[serde(default)]
    recency: Vec<RawRecency>,
    #[serde(default)]
    rate: Vec<RawRate>,
    #[serde(default)]
    total: Vec<RawTotal>,
    #[serde(default)]
    calendar: Vec<RawCalendar>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRecency {
    tool: String,
    after: String,
    within: Window,
    #[serde(default, rename = "match")]
    matching: Matching,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRate {
    tool: String,
    at_most: u64,
    within: Window,
    #[serde(default, rename = "match")]
    matching: Matching,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTotal {
    tool: String,
    sum: String,
    at_most: Amount,
    within: Window,
    #[serde(default, rename = "match")]
    matching: Matching,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCalendar {
    tool: String,
    #[serde(default)]
    zone: Option<String>,
    #[serde(default)]
    weekdays: Option<Vec<Day>>,
    #[serde(default)]
    from: Option<Time>,
    #[serde(default)]
    until: Option<Time>,
    #[serde(default)]
    first_date: Option<Date>,
    #[serde(default)]
    last_date: Option<Date>,
    #[serde(default)]
    except_dates: Vec<Date>,
}

impl RawCalendar {
    fn calendar(self) -> Result<Rule, String> {
        let tool = self.tool;
        let zone = match self.zone.as_deref() {
            None => TimeZone::UTC,
            Some(name) => {
                TimeZone::get(name).map_err(|error| format!("calendar for {tool}: zone {name:?}: {error}"))?
            }
        };
        let hours = match (self.from, self.until) {
            (None, None) => None,
            (Some(from), Some(until)) if from != until => Some((from, until)),
            (Some(_), Some(_)) => return Err(format!("calendar for {tool}: `from` and `until` are equal")),
            _ => return Err(format!("calendar for {tool}: `from` and `until` come together")),
        };
        if self.weekdays.as_ref().is_some_and(Vec::is_empty) {
            return Err(format!(
                "calendar for {tool}: `weekdays` is empty, so no call could run"
            ));
        }
        Ok(Rule {
            check: Check::Calendar(Calendar {
                zone,
                weekdays: self.weekdays.map(|days| days.into_iter().map(Weekday::from).collect()),
                hours,
                first_date: self.first_date,
                last_date: self.last_date,
                except_dates: self.except_dates,
            }),
            tool,
        })
    }
}

impl Config {
    /// The file `--config` names. A relative `store` is relative to it; without one, the store
    /// is `appa/temporal.json` in the user's state directory.
    pub fn load(path: &Path) -> Result<Config, String> {
        let text = std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
        Config::parse(&text, path.parent().unwrap_or(Path::new(".")))
            .map_err(|error| format!("{}: {error}", path.display()))
    }

    pub(crate) fn parse(text: &str, base: &Path) -> Result<Config, String> {
        let raw: RawConfig = toml::from_str(text).map_err(|error| error.to_string())?;
        let store = match raw.store {
            Some(store) => base.join(store),
            None => state_home()
                .ok_or("no store is configured and neither XDG_STATE_HOME nor HOME is set")?
                .join("appa/temporal.json"),
        };
        let mut rules: Vec<Rule> = Vec::new();
        rules.extend(raw.recency.into_iter().map(|rule| Rule {
            tool: rule.tool,
            check: Check::Recency {
                after: rule.after,
                within: rule.within,
                matching: rule.matching,
            },
        }));
        rules.extend(raw.rate.into_iter().map(|rule| Rule {
            tool: rule.tool,
            check: Check::Rate {
                at_most: rule.at_most,
                within: rule.within,
                matching: rule.matching,
            },
        }));
        rules.extend(raw.total.into_iter().map(|rule| Rule {
            tool: rule.tool,
            check: Check::Total {
                sum: rule.sum,
                at_most: rule.at_most,
                within: rule.within,
                matching: rule.matching,
            },
        }));
        for calendar in raw.calendar {
            rules.push(calendar.calendar()?);
        }
        Ok(Config {
            store,
            settle_wait: Duration::from_millis(raw.settle_wait_ms.unwrap_or(2000)),
            rules,
        })
    }

    /// Whether a rule gates calls of `tool`.
    pub fn gates(&self, tool: &str) -> bool {
        self.rules.iter().any(|rule| rule.tool == tool)
    }

    /// Whether a rule reads earlier calls of `tool`: only those enter the store.
    pub fn counts(&self, tool: &str) -> bool {
        self.rules.iter().any(|rule| match &rule.check {
            Check::Recency { after, .. } => after == tool,
            Check::Rate { .. } | Check::Total { .. } => rule.tool == tool,
            Check::Calendar(_) => false,
        })
    }

    /// The longest window any rule reads: an older call no rule can count.
    pub fn horizon(&self) -> SignedDuration {
        self.rules
            .iter()
            .filter_map(|rule| match &rule.check {
                Check::Recency { within, .. } | Check::Rate { within, .. } | Check::Total { within, .. } => {
                    Some(within.0)
                }
                Check::Calendar(_) => None,
            })
            .max()
            .unwrap_or(SignedDuration::ZERO)
    }
}

fn state_home() -> Option<PathBuf> {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shipped example is the format's reference: it must load, rule for rule.
    #[test]
    fn the_example_configuration_loads() {
        let config = Config::load(Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/temporal.toml"))).unwrap();
        let kinds: Vec<&str> = config
            .rules
            .iter()
            .map(|rule| match rule.check {
                Check::Recency { .. } => "recency",
                Check::Rate { .. } => "rate",
                Check::Total { .. } => "total",
                Check::Calendar(_) => "calendar",
            })
            .collect();
        assert_eq!(kinds, ["recency", "rate", "total", "calendar"]);
        assert_eq!(config.horizon(), SignedDuration::from_hours(24));
        assert!(config.counts("mcp/ops/backup") && !config.gates("mcp/ops/backup"));
    }

    #[test]
    fn a_window_reads_days_as_24_hours_and_refuses_calendar_units() {
        assert_eq!(
            Window::try_from("7d".to_string()).unwrap().0,
            SignedDuration::from_hours(168)
        );
        assert_eq!(
            Window::try_from("PT90S".to_string()).unwrap().0,
            SignedDuration::from_secs(90)
        );
        assert!(Window::try_from("1 month".to_string()).is_err());
        assert!(Window::try_from("0s".to_string()).is_err());
    }
}
