"""The readers for many people behind one deployment.

Each question is asked with the key of the person the session acts for, so nobody learns what
only a colleague can see. There is no `viewer`: the deployment says who that person is.
"""

from consult import serve
from ticket_readers import SHARED_TEMPLATES, api, check_templates, person_behind, readers_of


def answer(request):
    check_templates(request, SHARED_TEMPLATES)
    service, artifact = api(), request["artifact"]
    if "member" in artifact:
        return person_behind(service, artifact["member"])
    return readers_of(service, artifact["selector"])


if __name__ == "__main__":
    serve("audience", ["tickets"], answer)
