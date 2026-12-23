"""Labels a call about files: who may read what it returns, who reads what it writes, and who may
read the stored text that it copies.

`readers.py` lists these people. A list cannot hold everyone, so only this script can say that a
file is public: when anyone can find it. A file that is open to whoever has its link is not.
"""

from account import Account
from consult import CannotAnswer, NotFound, serve
from readers import file_of, link_of


def answer(request):
    call, admitted = request["artifact"]["args"], request["declaration"]["audiences"]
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

    label = {"delta": {}, "requires": {}, "emits": []}
    if call["name"] == "mcp/files/get_file":
        # The result also names the folder of the file.
        readers = who_reads("id")
        label["delta"] = {"audience": ["self"]} if shows_a_link(account, call["arguments"]["id"]) else may_read(readers)
    elif call["name"] == "mcp/files/create_file":
        folder = who_reads("folder")
        label["requires"] = {"audience": {"contains": folder}}
        # A new file is open to the same people as its folder. When a link opens the folder, the id
        # in the result is a link too, so only they may get it.
        if folder != "public" and link_of(account, call["arguments"]["folder"]) == "open":
            label["delta"] = may_read(folder)
    elif call["name"] == "mcp/files/update_file":
        label["requires"] = {"audience": {"contains": who_reads("id")}}
    elif call["name"] == "mcp/files/copy_text":
        # The text that is copied is not in the call. `forwards` says who may read it, so OpenAPPA
        # compares these people, and those of the session, with the readers of the other file.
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
    serve("annotation", ["files.file-label", "files.create-label", "files.copy-label"], answer)
