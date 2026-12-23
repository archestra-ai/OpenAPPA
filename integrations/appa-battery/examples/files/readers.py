"""Who can open one file, asked of Files with the key of the person who asks.

  viewer             the person behind the key; for one person only
  file/<id>/readers  everyone the file is shared with, its owner included

The same script serves one person and many: `APPA_PRINCIPAL` is set for many.
"""

import os

from account import PRINCIPAL_VARIABLE, Account
from consult import CannotAnswer, segment, serve

# A longer list cannot arrive in time. Refuse it, and never answer with a part of it.
MAX_PAGES = 20


def answer(request):
    templates = ["file/<id>/readers"]
    if not os.environ.get(PRINCIPAL_VARIABLE):
        templates.append("viewer")
    declared = request["declaration"]["templates"]
    if sorted(declared) != sorted(templates):
        raise CannotAnswer(f"the policy declares {declared!r}, this script serves {templates!r}")
    if "member" in request["artifact"]:
        return {"principal": None}  # Every reader is an address already.
    account, selector = Account(), request["artifact"]["selector"]
    if selector == "viewer" and "viewer" in templates:
        return {"members": [account.person]}
    parts = selector.split("/")
    if len(parts) != 3 or parts[0] != "file" or parts[2] != "readers":
        raise CannotAnswer("the policy asked for readers this script does not serve")
    return {"members": sorted(file_readers(account, parts[1]))}


def file_readers(account, file_id):
    found, page = set(), 1
    while page:
        if page > MAX_PAGES:
            raise CannotAnswer("the list of people is too long to read in time")
        shared = account.service.get(f"/api/files/{segment(file_id, 'the file id')}/people", page=page)
        found |= {account.reader(person["email"]) for person in shared["people"]}
        page = shared.get("next_page")
    return found


if __name__ == "__main__":
    serve("audience", ["files"], answer)
