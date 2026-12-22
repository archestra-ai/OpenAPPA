"""Labels a call to any server by the words in the tool's name.

A read keeps its result inside the organization and marks it as suspicious. Any other call
needs trusted data that everyone may read. That is strict on purpose: a tool that needs less
gets its own rule in the root config.
"""

import re

from consult import serve

READS = {"get", "list", "read", "search", "find", "describe", "count"}


def answer(request):
    name = request["artifact"]["args"]["name"].rsplit("/", 1)[-1]
    first_word = re.split(r"[^a-z]", re.sub(r"(?<=[a-z])(?=[A-Z])", "_", name).lower())[0]
    delta = {"trust": "suspicious", "audience": ["internal"]}
    if first_word in READS:
        return {"delta": delta, "requires": {}, "emits": []}
    return {"delta": delta, "requires": {"trust": "trusted", "audience": {"contains": "public"}}, "emits": []}


if __name__ == "__main__":
    serve("annotation", ["call-judge.tool-call"], answer)
