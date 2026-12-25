# Scripts

A script answers one question of OpenAPPA. It runs once for each question, reads one JSON object
from standard input, writes one JSON object to standard output, and ends.

Copy `examples/tickets/consult.py` into the battery and use it in every script. It checks the
request, reads the address and key, limits time and size, does not follow redirects, and turns every
problem into "no answer". List it in `helpers` with the other files.

```python
from consult import CannotAnswer, serve


def answer(request):
    ...
    return {"ruling": "approve"}


if __name__ == "__main__":
    serve("authority", ["payments.refund-limit"], answer)
```

## What a script gets and answers

The request is `{"version": 1, "kind": …, "name": …, "declaration": {…}, "artifact": {…}}`. The answer
is `{"version": 1, "answer": …}`, and `serve` adds the outer part. Any other field in an answer makes
OpenAPPA discard it.

| Script | `serve` kind | `artifact` holds | `answer` returns |
|---|---|---|---|
| Finds readers | `audience` | `selector`, or `member` | `{"members": ["ana@example.com"]}`, or `{"principal": "ana@example.com"}` |
| Labels a call | `annotation` | `args` with `name`, `description`, `arguments`; and `context` | `{"delta": {…}, "requires": {…}, "emits": []}` |
| Adds facts | `context` | `tool`, `arguments` | any JSON, or `None` when the call is not about this service |
| Approves | `authority` | `tool`, `arguments`, `requirements` | `{"ruling": "approve"}` or `{"ruling": "deny"}`, with an optional `reason` |
| Cleans | `sanitizer` | `body`, and `tool`; for a result also the `arguments` of its call | `{"body": …}` |

`name` is the name in the rules, such as `payments.refund-limit`. For readers and facts, it is the name
in `[externals.audience.<name>]` or `[externals.context.<name>]`.

### Readers

- `declaration.templates` lists the templates that the policy declares. Compare them with the ones that
  the script serves, before you read the key. Give no answer when they differ.
- `selector` is a filled template, such as `ticket/T-1/readers`. Check each part before you use it.
- A reader is an email address that the service verified. If there is none, use `<battery>:<id>`, such
  as `tickets:17`. An address that the person typed and nobody verified can belong to someone else.
- `member` asks for the person behind one such id. Answer `{"principal": None}` when you do not know, and
  for a link.
- Leave out people who left. Include everyone who can really read the record: members and people it is
  shared with.
- When the record is open to anyone who has its link, add the reader `<battery>:link/<record id>`. That is
  not everyone: see "A link is not public" in [rules.md](rules.md).
- When anyone can find the record, no list is right. Give no answer here, and let the script that labels the
  call answer `"public"`.
- Read every page. If the list is too long to read in time, give no answer. Never return a part of it.

### Labels

```python
return {
    "delta": {"trust": "suspicious", "audience": ["internal"]},
    "requires": {"trust": "trusted", "audience": {"contains": ["internal"]}, "attention": [], "history": []},
    "emits": [],
}
```

- `forwards` says who may read stored text that the call sends, in the same form as `delta`. Leave it out when
  the call sends only its arguments.
- `delta` and `requires` take what a rule takes. For everyone, write `"public"` as a string and not in a
  list: `"audience": {"contains": "public"}`.
- Leave out `trust` when nothing suspicious is in the result. `trusted` cannot raise the session.
- `emits` and `history` are effects: `"history": [{"contains": "warehouse.exported"}]`. If the
  annotator lists marks, `requires` must have `attention`. If it lists effects, the answer must have
  `emits`, and `requires` must have `history`. All three can be empty lists.
- Answer only with what the annotator lists. `declaration` holds those lists, with the real id in a
  lookup.
- `args.name` holds the server's name in that deployment, which the root policy can change. Decide by the
  tool's own name only: `args["name"].rpartition("/")[2]`.
- **Say what the agent can do.** Without an answer, the agent reads that the same call will not help until a
  person fixes something. Where that is not true, raise `CannotAnswer(reason, retry="revise",
  arguments=["id"])` for a wrong argument, such as a record that does not exist, or `retry="later"` when the
  service is busy or slow. `consult.py` already does the second one. Only a script that labels a call can do
  this.
- **The agent never reads your reason.** It goes to the log. The agent gets only the names in `arguments`:
  "Declare or fix `id`, then make the call again." So name the one argument whose change lets the call
  through, and no other. When you refuse a value that is not wrong, such as a default that returns too
  much, the agent cannot learn which value passes. Say in the README which one does.
- `context` holds the facts, by name: `{"tickets": {"answer": …}}` or `{"tickets": {"error": "…"}}`. A
  missing or failed fact means "unknown": use the stricter label.

### Approvals

- `requirements` lists all that the call breaks, such as
  `[{"kind": "attention", "mark": "payments.refund"}]`. Approve only when the list holds exactly what
  this script may decide.
- Read the amount, currency, or person from `arguments`. Check the type: `"100"`, `true`, `-5`, and a
  missing value are all possible. The agent writes the arguments, so never trust a text such as
  `"approved_by": "Ana"`.
- `reason` goes to the agent. Say what would be approved.
- A limit holds for one call. Several small calls in a row all pass, so tell the user.
- To decide with facts from the service, such as the total of an order, ask the service. Do not take
  them from the arguments.

### Cleaning

- `body` is text, and `declaration.on` says what it holds: the result of the tool, or for
  `tool_input` the arguments as one JSON object. Read JSON with `json.loads`, and answer with text too.
- Return the same shape. Keep a list of the fields that are safe, and drop every other field. An id is not
  always safe: see "A link is not public" in [rules.md](rules.md).
- The agent writes the arguments of a call, so a name can be in any of its fields. For
  `tool_input`, also check each value: a number in a range, or a word from a fixed list.
- For a result, `arguments` holds what the agent asked for. Use it when the service answers more than the
  question, such as a search that also finds longer names. A script that needs it gives no answer when it is missing.
- Return an empty body unchanged: validations run with empty results.

## Rules for every script

- **No answer is safe, a wrong answer is not.** If anything is missing, unknown, or in another shape,
  raise `CannotAnswer`. OpenAPPA then refuses the call.
- **A few seconds.** The usual limit is 5 seconds for one question. Ask the service as few times as
  possible.
- **Python only,** with the standard library. Nothing gets installed. Write code that Python 3.9 runs:
  no `match`, and no `X | None` in annotations.
- **Any Python from 3.9 on.** A deployment can run the scripts with a much newer `python3` than yours, as
  Archestra does. The standard library changes between versions. For example, `html.parser` gives a tag
  that does not end as text in Python 3.9, and drops it without a word in a newer one. So never rely on
  what a module does with input that is broken. Decide it in the script.
- **Read only.** Use `GET`, or a query that changes nothing. The one other call is the exchange of a key for a
  short-lived token: see "Keys that expire" in [package.md](package.md).
- **Keep no state.** Each question starts a new process, and files do not stay.
- **Print nothing private.** Errors go to a log: no key, name, address, or response body.
- **Keys** come only from the variables in `token_env` and `principal_token_env`. The service's address is
  one of them too. The user sets both, so never write an address of the user's service into a script.
- **A person's key answers only for that person.** When `APPA_PRINCIPAL` is set, check whose account
  the key opens, as the package reference says under "Each person's own key". When a call
  fails with it, never ask again with the shared key. Only a person who supplied no key can be served by
  the shared one, and only if `principal_token_fallback` names it.
- Send the key only to that address.

## Test each script

Write `test_<battery>.py` beside the scripts. Use `examples/tickets/test_tickets.py` as a reference: it
runs each script as OpenAPPA does, against a small stand-in for the service. Run the tests with every Python
that the machine has, and at least with the oldest and the newest: `python3.9`, `python3.14`, or
`uv python list`. A test that passes with one of them proves nothing about the other. Test at least:

- a normal answer;
- a record that does not exist, a wrong key, and a response of another shape: no answer;
- every page is read, and people who left are gone;
- for `multi-user.toml`: two people, each with their own key, get their own answers; the key of a
  colleague is refused; a personal account counts as the person, where the service has them;
- for a shared key: it opens no record for a person who has a key; with `principal_token_fallback`, a record
  that does not list a person without a key is never called theirs; one that belongs to a person is refused; one
  that acts for people never asks without a person;
- for a label: a wrong id answers with `"revise"`, and the same call under another server name gets the
  same label;
- for content that makes the service open an address: what only calculates passes, each kind that asks is
  found, also behind a comma or a text in quotes, and a kind that the script does not know counts as one
  that asks;
- for a copy: it reaches only people who can read the record, also when the session has read nothing;
- with a root policy that lets a person approve what a data rule stops: such a call of the battery waits
  for that person without the line of "What the root policy adds", and is refused with it;
- a record open by link has the link as a reader, and only a record that anyone can find is `public`;
- for an approval: the limit itself, just above it, a wrong type, and a second broken rule;
- for cleaning: a new field that nobody listed is gone;
- for cleaning a list for more readers: no id or address of a record that is open by link is left, and none
  where the service does not say. Look for them in the whole answer, also after two cleanings in either order.
