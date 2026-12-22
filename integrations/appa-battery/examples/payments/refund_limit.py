"""Approves a refund up to a limit, in place of a person.

It reads the amount from the call and nothing else. `deny` leaves the call blocked; where the
deployment also lets a person approve refunds, the agent can still ask that person.
"""

from consult import CannotAnswer, serve

LIMIT = 100
CURRENCY = "EUR"
MARK = "payments.refund"


def answer(request):
    artifact = request["artifact"]
    if artifact["requirements"] != [{"kind": "attention", "mark": MARK}]:
        # The call also breaks another rule, such as the trust it requires.
        return {"ruling": "deny", "reason": "This script decides the amount of a refund, and nothing else."}
    amount = artifact["arguments"].get("amount")
    if isinstance(amount, bool) or not isinstance(amount, (int, float)) or not amount > 0:
        raise CannotAnswer("the amount is not a positive number")
    if artifact["arguments"].get("currency") != CURRENCY or amount > LIMIT:
        return {"ruling": "deny", "reason": f"Only refunds up to {LIMIT} {CURRENCY} are approved automatically."}
    return {"ruling": "approve", "reason": f"The refund is within {LIMIT} {CURRENCY}."}


if __name__ == "__main__":
    serve("authority", ["payments.refund-limit"], answer)
