"""Labels a call about files: who may read what it returns, who reads what it writes, and who may
read the stored text that it copies.

`readers.py` lists these people. A list cannot hold everyone, so only this script can say that a
file is public: when anyone can find it. A file that is open to whoever has its link is not.
"""

from account import Account
from consult import CannotAnswer, NotFound, serve
from readers import link_of


def answer(request):
    call, admitted = request["artifact"]["args"], request["declaration"]["audiences"]

    def who_reads(argument):
        """The readers of the file that this argument names: "public", or a list."""
        file_id = call["arguments"].get(argument)
        readers = f"@files:file/{file_id}/readers"
        if readers not in admitted:
            raise CannotAnswer("the policy does not admit this file's readers")
        try:
            return "public" if link_of(Account(), file_id) == "listed" else [readers]
        except NotFound:
            raise CannotAnswer("there is no such file", retry="revise", arguments=[argument]) from None

    label = {"delta": {}, "requires": {}, "emits": []}
    if call["name"] == "mcp/files/get_file":
        label["delta"] = may_read(who_reads("id"))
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


def may_read(readers):
    """As `delta` and `forwards` say it: what everyone may read has no entry."""
    return {} if readers == "public" else {"audience": readers}


if __name__ == "__main__":
    serve("annotation", ["files.file-label", "files.copy-label"], answer)
