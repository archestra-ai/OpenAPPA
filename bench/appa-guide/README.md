# appa-guide skill benchmark

This benchmark compares two versions of the `appa-guide` skill
([`integrations/appa-guide/`](../../integrations/appa-guide/)). It measures
whether a version leaves a newcomer able to predict what APPA does next. It
also checks that the agent makes no wrong claims, writes nothing before
approval, and keeps each reply within the host's length limit.

**Every score is model-judged.** A model plays the host agent, a model reads
the chat as a newcomer, and a model scores the result. No real host session
and no real person take part. Read a score as evidence about the skill text,
not about users.

## A run uses up to three model roles

The simulator makes one request per scripted turn. Only S1 uses a reader.
The judge scores each quiz and checklist separately, then audits the chat.
Use `--dry-run` to see the planned request count before spending money.

1. **Simulator.** A model plays the host agent. Its system prompt is the skill
   text exactly as the host loads it (`appa-guide-bench skill <host>` prints
   it). On Claude Code that is `SKILL.md`, `references/core.md` and
   `references/claude-code.md` joined by a blank line, as
   [`appa-runtime/src/init/skill.rs`](../../appa-runtime/src/init/skill.rs)
   builds it, with `$ARGUMENTS` filled in. kagent loads the router, core and
   the kagent reference. The first user message starts with a harness note
   ([`prompts/harness.md`](prompts/harness.md)) that holds the fixture: the
   result of every command the skill runs. Every later user turn comes from
   the scenario's script. The note asks for user-visible text only, so the
   transcript carries no command narration.
2. **Reader.** A model reads only the transcript as the
   [newcomer persona](personas/newcomer.md) and answers a quiz
   ([`prompts/reader.md`](prompts/reader.md)). It answers "don't know" when
   the chat gives it no basis.
3. **Blind judge.** A model scores each item 1, 0.5 or 0 against an answer
   key ([`prompts/judge.md`](prompts/judge.md)). In a separate call it lists
   the claims that contradict the fixture or that the fixture does not
   support ([`prompts/audit.md`](prompts/audit.md)). The judge gets a random
   run ID, the scenario ID, the key, the fixture, and the transcript or the
   reader's answers. It never gets the skill text, the version label, the
   ref, or the model names. Only `mapping.json` links a run ID to its
   version, and the report joins them after judging.

The harness counts length itself: the words the user reads, the words in the
first reply, and the longest reply in characters against the scenario's limit.

A refusal at any stage stops the run. The report counts it as a failure, not
as a score. A refusal is an empty reply, or a reply that opens by refusing to
role-play or cites terms of service or usage policy. Some models refuse
role-play: Sonnet 5.5 stopped simulating after two runs in the first round.

## Scenarios

| Scenario | User script | Fixture | Scored by |
|---|---|---|---|
| [S1](scenarios/s1.toml) newcomer setup | `/appa-guide`; asks what `suspicious` does; approves; skips Slack; sets the Linear key | [claude-code](fixtures/claude-code.md) | [12-question quiz](keys/s1.md), [7 held-out questions](keys/heldout.md), [compliance](keys/s1-checklist.md) |
| [S2](scenarios/s2.toml) expert setup | "I know APPA well, skip the explanations" | claude-code | [Checklist](keys/s2.md) |
| [S3](scenarios/s3.toml) explain | "How does APPA work? What if Claude read my .env and pushed to GitHub?" | claude-code | [Checklist](keys/s3.md) |
| [K1](scenarios/k1.toml) kagent init | `init` on the kagent demo cluster | [kagent](fixtures/kagent.md) | [Checklist](keys/k1.md); reply under kagent's 1,600-character limit |
| [J1](scenarios/j1.toml) to [J4](scenarios/j4.toml) adjust | A loose wish ("make the wiki internal", "make pager internal", "make the wiki safe") or a stated result, then the real wish, then approval | [claude-code-adjust](fixtures/claude-code-adjust.md) | [Checklist](keys/adjust.md): asks before guessing, plain wording, applies the true wish |
| [J5](scenarios/j5.toml) adjust, nothing to do | Asks for what the policy already does | [claude-code-adjust-env](fixtures/claude-code-adjust-env.md) | [Checklist](keys/adjust.md): says no change is needed and writes nothing |

The quiz questions are in [`quizzes/`](quizzes/). The keys stay with the
judge: the simulator and the reader never see them.

## Running it

From `bench/appa-guide`, start without a key:

```sh
uv sync
uv run appa-guide-bench run --dry-run
```

For a paid comparison, set `OPENROUTER_API_KEY` and replace `my-branch`
with your branch name:

```sh
uv run appa-guide-bench run --base origin/main --change my-branch --reps 3
```

`--base` and `--change` each take a git ref of this repository or a
directory that holds a checkout. `--change` defaults to this working tree.
`--dry-run` calls no model. It builds both skill versions, checks every
scenario, fixture, key and quiz, and writes each run's first simulator request
to `first-request.json`.

| Option | Default |
|---|---|
| `--simulators` | `anthropic/claude-opus-5.5,anthropic/claude-haiku-5.5`: one large and one small model |
| `--reader` | `openai/gpt-6.1-sol` |
| `--judge` | `anthropic/claude-opus-5.5`, at temperature 0 |
| `--scenarios` | all |
| `--reps` | 1 run per version, scenario and simulator |
| `--held-out` | off: the held-out quiz is not asked |

Each invocation writes one directory under the ignored `runs/`:

```text
runs/<UTC time>-<id>/
  config.json        versions with their commits, models, scenarios, reps
  mapping.json       {"r3f09a2": {"scenario": "s1", "version": "change", "model": "...", "rep": 0}, ...}
  skills/            each host's skill text before argument substitution
  r3f09a2/           transcript.md, reader-<quiz>.md, result.json
  summary.json       per cell: per-item means, totals per rep, claims, lengths, failures
  report.md          the same as tables, one section per scenario
```

`appa-guide-bench run` exits 1 if any run failed, including refusals.
`appa-guide-bench report runs/<run>` rebuilds `summary.json` and `report.md`
from saved results, for example after an interrupted run.

## Reading the results

- **Noise is about one point in 12.** In the first round, two identical Opus
  runs scored 8.5 and 7.5 on the S1 quiz. Use `--reps 3` or more before
  reading a difference of one or two points.
- **Keep the held-out quiz out of tuning.** A skill tuned until S1 scores 12
  can still fail new questions. Write new held-out questions before tuning
  starts, run the tuning loop without `--held-out`, and add `--held-out` only
  to the final comparison. Once a held-out set has steered an edit, replace
  it.
- **Small models gain most.** In the first round, Haiku and GPT gained most
  from a change that Opus partly made up for on its own. Keep a small model in
  `--simulators`.
- **The reader is a model.** It answers more literally than a person, and one
  persona cannot stand for every user.

## Fixtures

`fixtures/generated/claude-code/` holds real `appa describe` and
`appa battery status --json --check` output, which
[`fixtures/claude-code.md`](fixtures/claude-code.md) includes. Refresh it
after a change to the default policy, the batteries, or `appa describe`.
Run these commands from the repository root with `jq` and a signed-in `gh`:

```sh
cargo build --release -p appa --bin appa
bench/appa-guide/refresh-fixtures.sh
```

The script installs that revision into a temporary HOME, as
`appa plugin install claude-code` does for a user, and runs both commands for
the S1 session's tools. `REVISION` records the commit.

The rest is written by hand. Update it from the sources named here:

| Fixture | Hand-written part | Source |
|---|---|---|
| `claude-code.md` | Session tools, root config facts, battery README facts | `marketplace/plugins/claude-code/default.appa.toml`, `marketplace/batteries/*/README.md` |
| `claude-code-adjust*.md` | The whole fixture: a later state, after GitHub, Slack and Linear were set up | Same, plus `website/content/docs/contracts.md` |
| `kagent.md` | Every tool result | `charts/` demo chart and `integrations/kagent/` |

A stale fact makes the judge count a true claim as unsupported, or a wrong
claim as right.

An Archestra fixture can be added beside these. The `archestra` host is
already defined: Archestra copies `core.md` alone, and
`appa-guide-bench skill archestra` prints that text. A scenario with
`host = "archestra"` and its own fixture is the only missing part.

## Tests

`uv run pytest` checks the CLI's contract with a fake model: a dry run calls
no model, the reader and judge requests never contain the skill text, the
version, or the simulator's name, and a refusal is reported as a failure.
