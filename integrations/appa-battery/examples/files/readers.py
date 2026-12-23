"""Who can open one file, asked of Files with the key of the person who asks.

  viewer             the person behind the key; for one person only
  file/<id>/readers  everyone the file is shared with, its owner included

A file can also be open to anyone who has its link. That is not everyone: nobody finds the file
without the link, and Files cannot say who has it. So the link is one more reader of this file,
`files:link/<id>`. No other file has that reader, so the text can go back into this file, and
nowhere else. Private text cannot go into this file, because the link is a reader there.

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
        return {"principal": None}  # Nobody can say who has a link. All others are addresses.
    account, selector = Account(), request["artifact"]["selector"]
    if selector == "viewer" and "viewer" in templates:
        return {"members": [account.person]}
    parts = selector.split("/")
    if len(parts) != 3 or parts[0] != "file" or parts[2] != "readers":
        raise CannotAnswer("the policy asked for readers this script does not serve")
    return {"members": sorted(file_readers(account, parts[1]))}


def link_of(account, file_id):
    """Who can open the file without being named: nobody ("off"), whoever has the link ("open"),
    or everyone, because a search finds the file ("listed")."""
    return file_of(account, file_id)["link"]


def file_of(account, file_id):
    """A file or a folder. Files says the same about both.

    The `link` that Files gives is the one that counts: when the link of the folder opens the file
    too, it says so here. If a service tells only the file's own setting, ask about the folder as
    well, and add the link of the folder as a reader."""
    file = account.service.get(f"/api/files/{segment(file_id, 'the file id')}")
    if file["link"] not in ("off", "open", "listed"):
        raise CannotAnswer("the file is open in a way this script does not know")
    return file


def file_readers(account, file_id):
    link = link_of(account, file_id)
    if link == "listed":
        raise CannotAnswer("everyone can read this file; label_file.py says so")
    found, page = {f"files:link/{file_id}"} if link == "open" else set(), 1
    while page:
        if page > MAX_PAGES:
            raise CannotAnswer("the list of people is too long to read in time")
        shared = account.service.get(f"/api/files/{segment(file_id, 'the file id')}/people", page=page)
        found |= {account.reader(person["email"]) for person in shared["people"]}
        page = shared.get("next_page")
    return found


if __name__ == "__main__":
    serve("audience", ["files"], answer)
