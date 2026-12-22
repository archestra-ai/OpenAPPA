"""The readers for many people behind one deployment, asked with a service account's key.

A person's key would show what that person can see and hide the rest, so it is refused. There
is no `viewer`: the deployment says who each session acts for.
"""

from consult import CannotAnswer, serve
from ticket_readers import SHARED_TEMPLATES, api, check_templates, person_behind, readers_of


def answer(request):
    check_templates(request, SHARED_TEMPLATES)
    service, artifact = api(), request["artifact"]
    if service.get("/api/me").get("type") != "service_account":
        raise CannotAnswer("the key belongs to a person; use a service account's key")
    if "member" in artifact:
        return person_behind(service, artifact["member"])
    return readers_of(service, artifact["selector"])


if __name__ == "__main__":
    serve("audience", ["tickets"], answer)
