"""Labels a call about one file: who may read what it returns, or who reads what it writes.

`readers.py` lists these people. A list cannot hold everyone, so only this script can say that a
file is public: when anyone can find it. A file that is open to whoever has its link is not.
"""

from account import Account
from consult import CannotAnswer, serve
from readers import link_of


def answer(request):
    call = request["artifact"]["args"]
    file_id = call["arguments"].get("id")
    readers = f"@files:file/{file_id}/readers"
    if readers not in request["declaration"]["audiences"]:
        raise CannotAnswer("the policy does not admit this file's readers")
    public = link_of(Account(), file_id) == "listed"
    if call["name"] == "mcp/files/get_file":
        return {"delta": {} if public else {"audience": [readers]}, "requires": {}, "emits": []}
    if call["name"] == "mcp/files/update_file":
        reached = "public" if public else [readers]
        return {"delta": {}, "requires": {"audience": {"contains": reached}}, "emits": []}
    raise CannotAnswer("this script does not know the tool")


if __name__ == "__main__":
    serve("annotation", ["files.file-label"], answer)
