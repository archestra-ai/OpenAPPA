"""A Google for the tests: accounts, groups and files, answered as its APIs do."""

import re
import urllib.parse

from drive_sharing import DOCS, DOCUMENT, DRIVE, USERINFO
from google_client import Forbidden, NotFound
from workspace_directory import ROOT as DIRECTORY

ALICE = "alice@corp.com"


def user(email, role="writer", **extra):
    return {"type": "user", "emailAddress": email, "role": role, **extra}


def group(email, role="writer"):
    return {"type": "group", "emailAddress": email, "role": role}


def domain(name, role="reader", **extra):
    return {"type": "domain", "domain": name, "role": role, **extra}


def link(role="reader", **extra):
    return {"type": "anyone", "role": role, **extra}


class Google:
    """`users` and `groups` are the company's Directory; None is a person that
    cannot read one. `files` holds each file's permissions, or None where Drive
    does not list them for the person."""

    def __init__(self, files, users=(ALICE, "bob@corp.com", "carol@corp.com"), groups=None, me=ALICE, hd="corp.com", **facts):
        self.files, self.groups, self.me, self.hd = files, groups or {}, me, hd
        self.users = None if users is None else {name: {} for name in users} if not isinstance(users, dict) else users
        self.facts, self.documents, self.labels = facts.get("facts", {}), facts.get("documents", {}), facts.get("labels", {})
        # Who saved the versions of a file: addresses, or None where Drive does not list them.
        self.revisions = facts.get("revisions", {})
        self.asked = []

    def __call__(self, url, **params):
        self.asked.append(url)
        if url == USERINFO:
            return {"email": self.me, "email_verified": True, **({"hd": self.hd} if self.hd else {})}
        if url == f"{DRIVE}/about":
            return {"user": {"emailAddress": self.me}}
        path = urllib.parse.unquote(url)
        if path.startswith(DIRECTORY):
            return self.directory(path[len(DIRECTORY) + 1 :], params)
        if path.startswith(DOCS):
            document = self.documents.get(path[len(DOCS) + 1 :])
            if document is None:
                raise Forbidden("the Docs API is not enabled")
            return document
        found = re.fullmatch(re.escape(DRIVE) + r"/files/([^/]+)(/\w+)?", path)
        if not found:
            raise AssertionError(f"unexpected call {url}")
        name, part = found.groups()
        assert part in ("/listLabels", "/revisions") or params["supportsAllDrives"] == "true"
        if name not in self.files:
            raise NotFound("no such file")
        if part == "/permissions":
            assert params["includePermissionsForView"] == "published"
            if self.files[name] is None:
                raise Forbidden("the person cannot share the file")
            # Two pages, as for a file with many readers.
            half = len(self.files[name]) // 2
            if "pageToken" in params:
                return {"permissions": self.files[name][half:]}
            return {"permissions": self.files[name][:half], "nextPageToken": "more"}
        if part == "/listLabels":
            return {"labels": self.labels[name]}
        if part == "/revisions":
            if self.revisions.get(name, ()) is None:
                raise Forbidden("the person cannot see the versions")
            return {"revisions": [{"lastModifyingUser": {"emailAddress": address, "me": address == self.me}} for address in self.revisions.get(name, ())]}
        facts = {"mimeType": "text/plain", "capabilities": {"canAddChildren": True, "canReadLabels": name in self.labels}}
        return {**facts, **self.facts.get(name, {})}

    def directory(self, path, params):
        if self.users is None:
            raise Forbidden("not an admin")
        if path == "users":
            assert params["customer"] == "my_customer"
            return {"users": [{"primaryEmail": name, **state} for name, state in self.users.items()]}
        kind, name = path.split("/")[:2]
        if kind == "users":
            if name not in self.users:
                raise Forbidden("another company's account")
            return {"primaryEmail": name, **self.users[name]}
        if name not in self.groups:
            raise NotFound("no such group")
        return {"members": self.groups[name]}


def doc(**extra):
    return {"mimeType": DOCUMENT, **extra}
