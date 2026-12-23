"""Cleans a list of files: only the id of each file and its link setting stay.

A name can hold a secret or an instruction, and so can a field that Files adds later. An id says
nothing about the file. But whoever has the id of a file that is open by link can open it: the id is
the link. So a list for everyone loses that id, and every id where Files does not say how the file
is open.

OpenAPPA can run both cleaners on one list, in either order, and the second one gets what the
first one left. So each keeps `link`, or the other could not know which ids to drop.
"""

import json
import re

from consult import CannotAnswer, serve

FOR_EVERYONE, NO_TEXT = "files.list-for-everyone", "files.list-no-text"
ID = re.compile(r"[A-Za-z0-9-]{1,64}")
LINKS = ("off", "open", "listed")


def clean(file, for_everyone):
    kept = {}
    if file.get("link") in LINKS:
        kept["link"] = file["link"]
    shown = kept.get("link") in ("off", "listed") or not for_everyone
    if shown and isinstance(file.get("id"), str) and ID.fullmatch(file["id"]):
        kept["id"] = file["id"]
    return kept


def answer(request):
    if request["declaration"]["on"] != "tool_output":
        raise CannotAnswer("this script cleans results only")
    body = request["artifact"]["body"]
    if not body:  # Nothing to clean. A validation runs with empty results.
        return {"body": body}
    try:
        files = (json.loads(body) if isinstance(body, str) else body)["files"]
        cleaned = {"files": [clean(file, request["name"] == FOR_EVERYONE) for file in files]}
    except (ValueError, TypeError, KeyError, AttributeError):
        raise CannotAnswer("the result is not a list of files") from None
    return {"body": json.dumps(cleaned) if isinstance(body, str) else cleaned}


if __name__ == "__main__":
    serve("sanitizer", [FOR_EVERYONE, NO_TEXT], answer)
