"""Keeps the figures of a report and drops everything that could name a customer.

The agent writes a report after it read deals, so a name can be in any text of it, also in a
field that sounds safe. Only small counts and values from a fixed list stay, one row for each
group and always in the same order.
"""

import json

from consult import CannotAnswer, serve

TITLE = "Deals report"
STAGES = {"new", "qualified", "won", "lost"}
COUNTRIES = {"DE", "ES", "FR", "GB", "US"}
# A larger number could be a phone number or a text written as digits.
LARGEST_COUNT = 100_000


def figures(rows):
    groups = {}
    for row in rows:
        if not isinstance(row, dict):
            raise CannotAnswer("a row of the report is not a record")
        country, stage, deals = str(row.get("country")), str(row.get("stage")), row.get("deals")
        # `True` is an int in Python, and no count.
        counted = type(deals) is int and 0 <= deals <= LARGEST_COUNT
        if country not in COUNTRIES or stage not in STAGES or not counted:
            continue
        if (country, stage) in groups:
            raise CannotAnswer("the report has two rows for one country and stage")
        groups[country, stage] = {"country": country, "stage": stage, "deals": deals}
    return [groups[group] for group in sorted(groups)]


def answer(request):
    if request["declaration"]["on"] != "tool_input":
        raise CannotAnswer("this script cleans calls only")
    rows = json.loads(request["artifact"]["body"]).get("rows")
    if not isinstance(rows, list):
        raise CannotAnswer("the report has no rows")
    return {"body": json.dumps({"title": TITLE, "rows": figures(rows)})}


if __name__ == "__main__":
    serve("sanitizer", ["crm.figures-only"], answer)
