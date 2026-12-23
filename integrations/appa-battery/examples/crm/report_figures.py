"""Keeps the figures of a report and drops everything that could name a customer.

The agent writes a report after it read deals, so a name can be in any text of it, also in a
field that sounds safe. Only small counts and values from a fixed list stay.
"""

import json
import re

from consult import CannotAnswer, serve

TITLE = "Deals report"
STAGES = {"new", "qualified", "won", "lost"}
COUNTRY = re.compile(r"[A-Z]{2}")
# A larger number could be a phone number or a text written as digits.
LARGEST_COUNT = 100_000


def figures(row):
    if not isinstance(row, dict):
        raise CannotAnswer("a row of the report is not a record")
    kept = {}
    if row.get("stage") in STAGES:
        kept["stage"] = row["stage"]
    if isinstance(row.get("country"), str) and COUNTRY.fullmatch(row["country"]):
        kept["country"] = row["country"]
    # `True` is an int in Python, and no count.
    if type(row.get("deals")) is int and 0 <= row["deals"] <= LARGEST_COUNT:
        kept["deals"] = row["deals"]
    return kept


def answer(request):
    if request["declaration"]["on"] != "tool_input":
        raise CannotAnswer("this script cleans calls only")
    rows = json.loads(request["artifact"]["body"]).get("rows")
    if not isinstance(rows, list):
        raise CannotAnswer("the report has no rows")
    return {"body": json.dumps({"title": TITLE, "rows": [figures(row) for row in rows]})}


if __name__ == "__main__":
    serve("sanitizer", ["crm.figures-only"], answer)
