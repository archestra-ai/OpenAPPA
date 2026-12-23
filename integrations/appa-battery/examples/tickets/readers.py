"""The readers for one person who runs OpenAPPA with their own Tickets key."""

from consult import serve
from ticket_readers import SHARED_TEMPLATES, api, check_templates, person_behind, reader, readers_of

SERVED = ["viewer", *SHARED_TEMPLATES]


def answer(request):
    check_templates(request, SERVED)
    service, artifact = api(), request["artifact"]
    if "member" in artifact:
        return person_behind(service, artifact["member"])
    if artifact["selector"] == "viewer":
        return {"members": [reader(service.get("/api/me"))]}
    return readers_of(service, artifact["selector"])


if __name__ == "__main__":
    serve("audience", ["tickets"], answer)
