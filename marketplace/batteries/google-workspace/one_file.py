"""Reduces a search to the ID of the one file that it finds.

A search result holds titles and text of many private files, so it stays with
the person. The ID alone tells nothing that a file holds, and it is a value of a
fixed form, so no instruction gets through. With it the session can still write
to a file that other people read."""

import json
import re
import sys

NAME = "google-workspace.one-file"
FILE_ID = re.compile(r"[A-Za-z0-9_-]{10,200}")
# A sanitizer that removes instructions reads these too, so they only state facts.
NONE = "No file that this person has opened has this title."
MANY = "More than one file has this title. The full title, or a link from the person, tells which one."


def found(body):
    """The search's answer, as Drive's MCP server gives it."""
    if isinstance(body, dict) and isinstance(body.get("content"), list):
        body = body["content"]
    if isinstance(body, list):
        texts = [block["text"] for block in body if isinstance(block, dict) and block.get("type") == "text"]
        if len(texts) != 1 or len(body) != 1:
            raise ValueError("the result is not one text")
        body = texts[0]
    if isinstance(body, str):
        body = json.loads(body)
    if not isinstance(body, dict) or not isinstance(body.get("files", []), list):
        raise ValueError("the result is not a list of files")
    return body


def one_file(body):
    if not body:
        return body  # Nothing to reduce.
    result = found(body)
    # Anyone can share a file under a title that the person uses, and the agent
    # would then write to that stranger. So the person must know the file.
    known = [file for file in result.get("files", []) if file.get("viewedByMeTime")]
    # Google gives a token for a next page also after the last file, so it says nothing.
    if len(known) > 1:
        return json.dumps({"files": [], "note": MANY})
    if not known:
        return json.dumps({"files": [], "note": NONE})
    file_id = known[0].get("id")
    if not isinstance(file_id, str) or not FILE_ID.fullmatch(file_id):
        raise ValueError("the file has no usable ID")
    return json.dumps({"files": [{"id": file_id}]})


def respond(consult):
    if not isinstance(consult, dict) or consult.get("version") != 1:
        raise ValueError("unsupported request version")
    if consult.get("kind") != "sanitizer" or consult.get("name") != NAME:
        raise ValueError("unexpected consult")
    if consult["declaration"].get("on") != "tool_output":
        raise ValueError("this script reduces results only")
    return {"body": one_file(consult["artifact"]["body"])}


if __name__ == "__main__":
    try:
        json.dump({"version": 1, "answer": respond(json.load(sys.stdin))}, sys.stdout)
        sys.stdout.write("\n")
    except Exception as error:
        # A parse error can quote the result, so only its kind is logged.
        print(f"google-workspace: a search was not reduced: {type(error).__name__}", file=sys.stderr)
        raise SystemExit(1)
