"""Who can read what in Tickets, asked of its REST API. Both reader scripts import this.

  full-members           every active member, without guests
  project/<key>/readers  everyone for an open project, else the people in it
  ticket/<id>/readers    the readers of the ticket's project, and the people it is shared with

A reader is the email address that Tickets verified, else `tickets:<id>`. A member who left
is no reader.

Two keys are possible. A person's own key asks what that person can see. The key of a service
account is shared: it lists the members, and it asks everything where the policy binds no
person's key.
"""

import os

from consult import Api, CannotAnswer, segment

URL_VARIABLE = "APPA_PROVIDER_TICKETS_URL"
TOKEN_VARIABLE = "APPA_PROVIDER_TICKETS_TOKEN"
SHARED_TOKEN_VARIABLE = "APPA_PROVIDER_TICKETS_SHARED_TOKEN"
# OpenAPPA sets it for many people: the address of the person the session acts for.
PRINCIPAL_VARIABLE = "APPA_PRINCIPAL"
SHARED_TEMPLATES = ["full-members", "project/<key>/readers", "ticket/<id>/readers"]
# A longer list cannot arrive in time. Refuse it, and never answer with a part of it.
MAX_PAGES = 20


class OtherAccount(CannotAnswer):
    """The key works, and it is not the key of the account that it has to be."""


def api():
    """Tickets, asked with the person's own key.

    OpenAPPA never starts a script whose person's key is missing. So without one, the policy
    binds none, and the shared key asks.
    """
    if not os.environ.get(TOKEN_VARIABLE) and os.environ.get(SHARED_TOKEN_VARIABLE):
        return shared_api()
    service = Api(URL_VARIABLE, TOKEN_VARIABLE)
    principal = os.environ.get(PRINCIPAL_VARIABLE)
    if principal and reader(service.get("/api/me")).lower() != principal.lower():
        raise OtherAccount("the key belongs to another account than the person's")
    return service


def shared_api():
    """Tickets, asked with the shared key. A person's key would show only what they can see."""
    service = Api(URL_VARIABLE, SHARED_TOKEN_VARIABLE)
    if service.get("/api/me").get("type") != "service_account":
        raise OtherAccount("the shared key belongs to a person; use a service account's key")
    return service


def directory(service):
    """Who lists the members: the shared key where there is one, else the key in use."""
    return shared_api() if os.environ.get(SHARED_TOKEN_VARIABLE) else service


def check_templates(request, served):
    """The policy and this script must agree on what it serves, before any key is read."""
    declared = request.get("declaration", {}).get("templates")
    if not isinstance(declared, list) or sorted(declared) != sorted(served):
        raise CannotAnswer(f"the policy declares {declared!r}, this script serves {served!r}")


def reader(person):
    email = person.get("email")
    if not email or not person.get("email_verified"):
        return f"tickets:{person['id']}"
    # The person keeps the name that OpenAPPA uses, which can hold other capitals.
    principal = os.environ.get(PRINCIPAL_VARIABLE, "")
    return principal if email.lower() == principal.lower() else email


def people(service, path):
    found, page = [], 1
    while page:
        if page > MAX_PAGES:
            raise CannotAnswer("the list of people is too long to read in time")
        answer = service.get(path, page=page)
        found += [person for person in answer["people"] if person["active"]]
        page = answer.get("next_page")
    return found


def full_members(service):
    return [reader(person) for person in people(directory(service), "/api/members") if not person["guest"]]


def project_readers(service, key):
    project = service.get(f"/api/projects/{segment(key, 'the project key')}")
    if project["access"] == "open":
        return full_members(service)
    if project["access"] == "restricted":
        return [reader(person) for person in people(service, f"/api/projects/{segment(key, 'the project key')}/members")]
    raise CannotAnswer("the project has an access setting this script does not know")


def ticket_readers(service, ticket_id):
    ticket = service.get(f"/api/tickets/{segment(ticket_id, 'the ticket id')}")
    shared = [reader(person) for person in ticket["shared_with"] if person["active"]]
    return project_readers(service, ticket["project"]) + shared


def readers_of(service, selector):
    parts = selector.split("/")
    if parts == ["full-members"]:
        readers = full_members(service)
    elif len(parts) == 3 and parts[0] == "project" and parts[2] == "readers":
        readers = project_readers(service, parts[1])
    elif len(parts) == 3 and parts[0] == "ticket" and parts[2] == "readers":
        readers = ticket_readers(service, parts[1])
    else:
        raise CannotAnswer("the policy asked for readers this script does not serve")
    return {"members": sorted(set(readers))}


def person_behind(service, member):
    """One `tickets:<id>` as its reader; `None` keeps the id as it is."""
    prefix, _, person_id = member.partition(":")
    if prefix != "tickets":
        return {"principal": None}
    return {"principal": reader(service.get(f"/api/members/{segment(person_id, 'the member id')}"))}
