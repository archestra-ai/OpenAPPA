//! Whether a battery keeps to the calls of its own tools.

use std::collections::BTreeSet;

/// How a battery's authorities and sanitizers can reach the calls of a server it does not
/// cover, one sentence each, from all its policy files. Empty for a battery that keeps to its
/// own calls. A tag routes both, and a mark routes an approval.
pub fn reaches_beyond(documents: &[toml::Table]) -> Vec<String> {
    let tools = || documents.iter().flat_map(|document| entries(document, "tool"));
    let used_tags: BTreeSet<String> = tools().flat_map(|tool| strings(tool.get("tags"))).collect();
    let required_marks: BTreeSet<String> = tools()
        .filter_map(|tool| tool.get("requires"))
        .flat_map(|requires| strings(requires.get("attention")))
        .chain(
            documents
                .iter()
                .flat_map(|document| entries(document, "annotator"))
                .flat_map(|annotator| strings(annotator.get("marks"))),
        )
        .collect();
    let mut found = Vec::new();
    for kind in ["authority", "sanitizer"] {
        for party in documents.iter().flat_map(|document| entries(document, kind)) {
            let name = party.get("name").and_then(toml::Value::as_str).unwrap_or_default();
            let permits = party.get("permits").and_then(toml::Value::as_table);
            // Attention alone is routed by the mark, whatever the tags.
            let routed_by_tag = permits.is_some_and(|permits| permits.keys().any(|permit| permit != "attention"));
            let tags: Vec<String> = strings(party.get("tags")).collect();
            if routed_by_tag && tags.is_empty() {
                found.push(format!(
                    "{kind} `{name}` has no tags, so it reaches the calls of every other server; give it a tag that only this battery's tools carry"
                ));
            }
            for tag in tags.iter().filter(|tag| routed_by_tag && !used_tags.contains(*tag)) {
                found.push(format!(
                    "{kind} `{name}` has the tag `{tag}`, which no tool of this battery carries"
                ));
            }
            for mark in strings(permits.and_then(|permits| permits.get("attention"))) {
                if !required_marks.contains(&mark) {
                    found.push(format!(
                        "{kind} `{name}` approves the mark `{mark}`, which no rule of this battery requires, so it can approve another server's calls"
                    ));
                }
            }
        }
    }
    found
}

/// The `[[policy.<kind>]]` entries of a policy file.
pub fn entries<'a>(document: &'a toml::Table, kind: &str) -> impl Iterator<Item = &'a toml::Table> {
    document
        .get("policy")
        .and_then(|policy| policy.get(kind))
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(toml::Value::as_table)
}

/// The strings of an array value, none for anything else.
pub fn strings(value: Option<&toml::Value>) -> impl Iterator<Item = String> {
    value
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(toml::Value::as_str)
        .map(str::to_owned)
}
