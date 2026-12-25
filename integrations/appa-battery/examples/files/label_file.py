"""Labels a call about files: who may read what it returns, who reads what it writes, who may read
the stored text that it copies, and whether its text makes Files open an address.

`readers.py` lists these people. A list cannot hold everyone, so only this script can say that a
file is public: when anyone can find it. A file that is open to whoever has its link is not.
`content.py` finds a formula that loads an address.
"""

from account import Account
from consult import CannotAnswer, NotFound, serve
from content import PLAIN, READS, kind_of
from readers import file_of, link_of

NEW_FILE = "files.new-file-label"
# The agent wrote the address that the formula loads, so everything that the session holds can be in it.
ONLY_PUBLIC_DATA = {"audience": {"contains": "public"}}


def answer(request):
    call, admitted = request["artifact"]["args"], request["declaration"]["audiences"]
    label = {"delta": {}, "requires": {}, "emits": []}
    # The root policy can give the server another name, so only the tool's own name decides.
    tool = call["name"].rpartition("/")[2]
    # What the text of the call can make Files do: see content.py.
    kind = kind_of(call["arguments"]) if tool in ("create_file", "update_file") else PLAIN
    if request["name"] == NEW_FILE:
        # Without a folder, only the person can open the new file, so private text may go into it. All
        # that decides is in the call: this asks Files nothing, and the policy gives it no key.
        if tool != "create_file" or "folder" in call["arguments"]:
            raise CannotAnswer("this label is only for a new file without a folder")
        label["requires"] = ONLY_PUBLIC_DATA if kind else {}
        if kind == READS:
            # The formula stays in the file, and reads what a later call writes there. Only the person
            # reads this file, and `forwards` says so. Public data is required too, so the call stops.
            label["forwards"] = {"audience": ["self"]}
        return label
    account = Account()

    def who_reads(argument):
        """The readers of the file that this argument names: "public", or a list."""
        file_id = call["arguments"].get(argument)
        readers = f"@files:file/{file_id}/readers"
        if readers not in admitted:
            raise CannotAnswer("the policy does not admit this file's readers")
        try:
            return "public" if link_of(account, file_id) == "listed" else [readers]
        except NotFound:
            raise CannotAnswer("there is no such file", retry="revise", arguments=[argument]) from None

    if tool == "get_file":
        # The result also names the folder of the file.
        readers = who_reads("id")
        label["delta"] = {"audience": ["self"]} if shows_a_link(account, call["arguments"]["id"]) else may_read(readers)
    elif tool == "create_file":
        folder = who_reads("folder")
        label["requires"] = ONLY_PUBLIC_DATA if kind else {"audience": {"contains": folder}}
        if kind == READS:
            # The formula stays in the new file, and reads what a later call writes there. The file is
            # as open as its folder, so the call passes only in a folder that anyone can find.
            label["forwards"] = may_read(folder)
        # A new file is open to the same people as its folder. When a link opens the folder, the id
        # in the result is a link too, so only they may get it.
        if folder != "public" and link_of(account, call["arguments"]["folder"]) == "open":
            label["delta"] = may_read(folder)
    elif tool == "update_file":
        readers = who_reads("id")
        label["requires"] = {"audience": {"contains": readers}}
        if kind:
            label["requires"] = ONLY_PUBLIC_DATA
        if kind == READS:
            # `update_file` changes a part of the file, and a formula in that part can read the rest,
            # now and later. The rest is not in the call. `forwards` says who may read it, so OpenAPPA
            # lets the call through only for a file that everyone may read.
            label["forwards"] = may_read(readers)
    elif tool == "copy_text":
        # The text that is copied is not in the call. `forwards` says who may read it, so OpenAPPA
        # compares these people, and those of the session, with the readers of the other file.
        # Files copies what a reader sees: the value of a formula, and never the formula. A service
        # that copies the formula needs the check of `content.py` here too, on the stored text.
        label["forwards"] = may_read(who_reads("id"))
        label["requires"] = {"audience": {"contains": who_reads("to")}}
    else:
        raise CannotAnswer("this script does not know the tool")
    return label


def shows_a_link(account, file_id):
    """Whether the id of the file's folder can let more people in than the file has readers."""
    folder = file_of(account, file_id).get("folder")
    if folder is None:
        return False
    try:
        return link_of(account, folder) == "open"
    except CannotAnswer:
        return True  # Files does not say who can open the folder.


def may_read(readers):
    """As `delta` and `forwards` say it: what everyone may read has no entry."""
    return {} if readers == "public" else {"audience": readers}


if __name__ == "__main__":
    serve("annotation", ["files.file-label", "files.create-label", "files.copy-label", NEW_FILE], answer)
