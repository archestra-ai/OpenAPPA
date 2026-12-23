"""Labels what one ticket returns: who may read it, and whether outsiders wrote in it.

Its readers are the ones the reader script finds. Customers write tickets by email, so the text
is suspicious unless every author is an active member who is no guest.
"""

from consult import CannotAnswer, segment, serve
from ticket_readers import api


def answer(request):
    arguments = request["artifact"]["args"]["arguments"]
    ticket_id = arguments.get("id")
    path = f"/api/tickets/{segment(ticket_id, 'the ticket id')}"
    readers = f"@tickets:ticket/{ticket_id}/readers"
    if readers not in request["declaration"]["audiences"]:
        raise CannotAnswer("the policy does not admit this ticket's readers")
    authors = api().get(f"{path}/authors")["people"]
    inside = authors and all(person["active"] and not person["guest"] for person in authors)
    delta = {"audience": [readers]}
    if not inside:
        delta["trust"] = "suspicious"
    return {"delta": delta, "requires": {}, "emits": []}


if __name__ == "__main__":
    serve("annotation", ["tickets.ticket-label"], answer)
