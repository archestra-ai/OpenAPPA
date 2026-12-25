"""What the scripts share that clean one result, so that it counts as trusted.

Each of them keeps what is listed as safe and drops the rest. None changes who
may read the result. A result in a form that the script does not know gets no
answer, and the agent then has only the result as it is.
"""

import json
import sys


def rewrite(body, clean):
    """The body with `clean` applied to the result in it. The result is one
    JSON object, or the content parts of an MCP result, each with the object
    as text."""
    found = json.loads(body) if isinstance(body, str) else body
    if isinstance(found, dict) and isinstance(found.get("content"), list):
        found = found["content"]
    if isinstance(found, dict):
        return json.dumps(clean(found))
    if not isinstance(found, list) or not found:
        raise ValueError("the result is in a form this script does not know")
    if not all(isinstance(part, dict) and part.get("type") == "text" and isinstance(part.get("text"), str) for part in found):
        raise ValueError("the result holds more than text")
    return json.dumps([{"type": "text", "text": json.dumps(clean(json.loads(part["text"])))} for part in found])


def tool_of(artifact):
    """The tool whose result this is. The root policy can give the server
    another name, so only the tool's own name counts."""
    return str(artifact.get("tool") or "").rpartition("/")[2]


def answer(consult, name, tools, clean, allowed=None):
    """The answer of the sanitizer `name` for a result of one of `tools`.
    `allowed(arguments)` can refuse a result by what Google says about its file."""
    if not isinstance(consult, dict) or consult.get("version") != 1:
        raise ValueError("unsupported request version")
    if consult.get("kind") != "sanitizer" or consult.get("name") != name:
        raise ValueError("unexpected consult")
    if (consult.get("declaration") or {}).get("on") != "tool_output":
        raise ValueError("this script cleans results only")
    artifact = consult["artifact"]
    body = artifact["body"]
    if not body and "arguments" not in artifact:
        return {"body": body}  # A check of the script, with no result to clean.
    arguments = artifact.get("arguments")
    arguments = arguments if isinstance(arguments, dict) else {}
    if tool_of(artifact) not in tools:
        raise ValueError("this script does not clean the results of this tool")
    if allowed and not allowed(arguments):
        raise ValueError("this result does not count as clean")
    return {"body": rewrite(body, lambda found: clean(found, arguments))}


def serve(name, respond):
    try:
        json.dump({"version": 1, "answer": respond(json.load(sys.stdin))}, sys.stdout)
        sys.stdout.write("\n")
    except Exception as error:
        # A parse error can quote the result, so only its kind is logged.
        print(f"google-workspace: {name} cleaned nothing: {type(error).__name__}", file=sys.stderr)
        raise SystemExit(1)
