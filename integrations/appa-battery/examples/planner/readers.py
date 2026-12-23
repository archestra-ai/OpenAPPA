"""Who is invited to one event, asked of Planner.

  viewer              the person behind the key; for one person only
  event/<id>/readers  everyone who is invited, the organizer included

One person asks with their own key. For many people, the company key asks as the person that
OpenAPPA names in `APPA_PRINCIPAL`: the company key alone would show the events of everyone.
"""

import os

from consult import Api, CannotAnswer, segment, serve

URL_VARIABLE = "APPA_PROVIDER_PLANNER_URL"


class Planner:
    def __init__(self):
        self.person = os.environ.get("APPA_PRINCIPAL", "")
        variable = "APPA_PROVIDER_PLANNER_COMPANY_KEY" if self.person else "APPA_PROVIDER_PLANNER_TOKEN"
        self.api = Api(URL_VARIABLE, variable)

    def get(self, path):
        answer = self.api.get(path, act_as=self.person) if self.person else self.api.get(path)
        # A service that ignores `act_as` would answer for the company.
        if self.person and answer["asked_as"].lower() != self.person.lower():
            raise CannotAnswer("Planner did not answer for this person")
        return answer


def reader(planner, address):
    """One reader. The person keeps the name that OpenAPPA uses, which can hold capitals."""
    address = address.lower()
    return planner.person if address == planner.person.lower() else address


def answer(request):
    planner = Planner()
    templates = ["event/<id>/readers"] if planner.person else ["viewer", "event/<id>/readers"]
    declared = request["declaration"]["templates"]
    if sorted(declared) != sorted(templates):
        raise CannotAnswer(f"the policy declares {declared!r}, this script serves {templates!r}")
    if "member" in request["artifact"]:
        return {"principal": None}  # Every reader is an address already.
    selector = request["artifact"]["selector"]
    if selector == "viewer" and "viewer" in templates:
        return {"members": [planner.get("/api/me")["email"].lower()]}
    parts = selector.split("/")
    if len(parts) != 3 or parts[0] != "event" or parts[2] != "readers":
        raise CannotAnswer("the policy asked for readers this script does not serve")
    event = planner.get(f"/api/events/{segment(parts[1], 'the event id')}")
    return {"members": sorted({reader(planner, person["email"]) for person in event["invited"]})}


if __name__ == "__main__":
    serve("audience", ["planner"], answer)
