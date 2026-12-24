"""The google-workspace audience source. The runtime runs this script once
for each membership read or member lookup, passes the consult request as
JSON on standard input, and reads one JSON answer from standard output.

  viewer                   the person who signed in
  full-members             every active Workspace user, without suspended and
                           archived accounts
  group/<group-address>    one Workspace group, nested groups expanded
  file/<file-id>           everyone who can open one Drive file

and the member lookup that resolves one `google-workspace:<address>` member to
its reader.

A member is an email address. `full-members` reports each account's primary
address, which the Workspace administers. The viewer's address is attested by
Google's own verified flag, and without it the viewer stays the qualified
`google-workspace:<address>`. A group reports each member under the address it
lists, whatever the member's domain. The lookup answers the account's primary
address, so an alias resolves to the same reader as the account.

A file's sharing is asked with the deployment's one key for everyone, which also
reads the Directory where it can, or without such a key with the person's own
sign-in. Any API error exits nonzero: the runtime treats that as no answer and
refuses the operation.
"""

import json
import os
import sys

from connections import DIRECTORY_VAR, Connections
from drive_sharing import SOURCE
from google_client import CLOSED, MissingCredential, quote, rest_api
from workspace_directory import ROOT, active_users, group_members

SINGLE_USER = ["viewer", "full-members", "group/<group-address>", "file/<file-id>"]
# A shared host names the session's person itself.
MULTI_USER = SINGLE_USER[1:]


def required_directory(connections):
    call = connections.directory_call()
    if call is None:
        raise MissingCredential(f"no {DIRECTORY_VAR} opens a company's Directory, so nobody can list these people")
    return call


def member_principal(connections, member):
    prefix = f"{SOURCE}:"
    if not member.startswith(prefix) or member == prefix:
        raise ValueError(f"{member!r} is not a google-workspace-qualified member")
    # A link, a group or a domain that a file is shared with is no user.
    name = member[len(prefix):]
    call = connections.directory_call() if "@" in name and not name.startswith("group-") else None
    if call is None:
        # Nobody can say that the address belongs to a user of another name.
        return None
    try:
        return call(f"{ROOT}/users/{quote(name)}")["primaryEmail"]
    except CLOSED:
        # The Workspace does not know this member, who stays the reader as written.
        return None


def members_of(connections, selector, served):
    kind, _, name = selector.partition("/")
    if selector == "viewer" and "viewer" in served:
        return [connections.person().email]
    if selector == "full-members":
        return active_users(required_directory(connections))
    if kind == "group" and name:
        return group_members(required_directory(connections), name)
    if kind == "file" and name:
        return connections.drive().people(name)
    raise ValueError(f"{selector!r} names no collection this source serves")


def answer(connections, artifact, served):
    if not isinstance(artifact, dict) or list(artifact) not in (["selector"], ["member"]):
        raise ValueError("the artifact must carry exactly a selector or a member")
    if "member" in artifact:
        return {"principal": member_principal(connections, artifact["member"])}
    return {"members": members_of(connections, artifact["selector"], served)}


def respond(request, environ, connect=rest_api, shared=False):
    served = MULTI_USER if shared else SINGLE_USER
    if request.get("version") != 1:
        raise ValueError("unsupported request version")
    if request.get("kind") != "audience":
        raise ValueError("unexpected consult kind")
    if request.get("name") != SOURCE:
        raise ValueError("unexpected source name")
    declared = (request.get("declaration") or {}).get("templates")
    if declared != served:
        # A policy and a script of different versions, refused before any
        # credential is read. Status 2 tells it apart from a provider failure.
        print(f"{SOURCE} audience source: the policy declares {declared!r}, this script serves {served!r}", file=sys.stderr)
        raise SystemExit(2)
    return answer(Connections(environ, shared, connect), request.get("artifact"), served)


def main(shared=False):
    try:
        result = respond(json.load(sys.stdin), os.environ, shared=shared)
        json.dump({"version": 1, "answer": result}, sys.stdout)
        sys.stdout.write("\n")
    except Exception as error:
        print(f"{SOURCE} audience source: {error}", file=sys.stderr)
        raise SystemExit(1)


if __name__ == "__main__":
    main()
