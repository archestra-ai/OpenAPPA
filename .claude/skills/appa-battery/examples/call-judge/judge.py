"""Labels a call to any server by the words in the tool's name.

What a tool returns stays inside the organization and is suspicious. A read sends its arguments
to the server, and a search text can hold what the agent has read. So only a server in INSIDE gets
internal data, and any other server gets what everyone may read. A call that is not a read needs
trusted data that everyone may read. That is strict on purpose: a tool that needs less gets its
own rule in the root config.
"""

import re

from consult import serve

# The MCP servers that only your organization reads. Put your own here.
INSIDE = {"wiki", "tracker"}
READS = {"get", "list", "read", "search", "find", "describe", "count"}


def answer(request):
    args = request["artifact"]["args"]
    *server, name = args["name"].split("/")
    first_word = re.split(r"[^a-z]", re.sub(r"(?<=[a-z])(?=[A-Z])", "_", name).lower())[0]
    if first_word not in READS:
        requires = {"trust": "trusted", "audience": {"contains": "public"}}
    elif not args["arguments"]:  # Nothing leaves with this call.
        requires = {}
    elif server[:1] == ["mcp"] and server[1] in INSIDE:
        requires = {"audience": {"contains": ["internal"]}}
    else:
        requires = {"audience": {"contains": "public"}}
    return {"delta": {"trust": "suspicious", "audience": ["internal"]}, "requires": requires, "emits": []}


if __name__ == "__main__":
    serve("annotation", ["call-judge.tool-call"], answer)
