"""Removes who the customer is from what CRM returns, so the rest can leave the organization.

It keeps only the fields listed here. A field that CRM adds later is removed too, until
someone decides that everyone may read it.
"""

import json

from consult import CannotAnswer, serve

PUBLIC_FIELDS = {"stage", "industry", "country", "product", "opened_on", "closed_on"}


def keep_public(value):
    if isinstance(value, list):
        return [keep_public(item) for item in value]
    if isinstance(value, dict):
        return {key: item for key, item in value.items() if key in PUBLIC_FIELDS and not isinstance(item, (dict, list))}
    raise CannotAnswer("the result holds text outside a record")


def answer(request):
    if request["declaration"]["on"] != "tool_output":
        raise CannotAnswer("this script cleans results only")
    body = request["artifact"]["body"]
    if not body:  # Nothing to clean. A validation runs with empty results.
        return {"body": body}
    if not isinstance(body, str):
        return {"body": keep_public(body)}
    try:
        records = json.loads(body)
    except ValueError:
        raise CannotAnswer("the result is not JSON") from None
    return {"body": json.dumps(keep_public(records))}


if __name__ == "__main__":
    serve("sanitizer", ["crm.remove-customers"], answer)
