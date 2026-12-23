"""Facts for the model: which tables a query names, and how the warehouse classifies each.

OpenAPPA asks every context provider about every call that an annotator labels, in the whole
deployment. So this script answers `null` for another server's call before it does any work.
It reports facts and no labels: the model decides.

The pattern finds plain names only. It misses a quoted name, the second table after a comma, and
more. So the script never says that its list is complete. The model reads the statement itself, and
treats a table that is not listed as unknown.
"""

import re

from consult import Api, NotFound, segment, serve

TOOL = "mcp/warehouse/run_query"
TABLE = re.compile(r"\b(?:from|join|into|update|table)\s+([a-z_][\w.]*)", re.IGNORECASE)
MAX_TABLES = 20


def answer(request):
    artifact = request["artifact"]
    if artifact["tool"] != TOOL:
        return None
    tables = sorted({name.lower() for name in TABLE.findall(str(artifact["arguments"].get("query")))})
    service = Api("APPA_PROVIDER_WAREHOUSE_URL", "APPA_PROVIDER_WAREHOUSE_TOKEN")
    facts = {}
    for table in tables[:MAX_TABLES]:
        try:
            facts[table] = service.get(f"/api/tables/{segment(table, 'the table')}")["classification"]
        except NotFound:
            facts[table] = "unknown table"
    return {"tables": facts}


if __name__ == "__main__":
    serve("context", ["warehouse"], answer)
