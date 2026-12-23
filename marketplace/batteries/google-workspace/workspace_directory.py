"""Who belongs to a Google Workspace, as its Directory says.

A Directory is optional. Personal accounts have none, and a company account
can sign in without access to it. Everyone but the person then counts as an
outsider, which only makes a check stricter.
"""

import threading

from google_client import CLOSED, GoogleError, each, paginated, quote

ROOT = "https://admin.googleapis.com/admin/directory/v1"
SCOPES = [
    "https://www.googleapis.com/auth/admin.directory.user.readonly",
    "https://www.googleapis.com/auth/admin.directory.group.member.readonly",
]


class Once:
    """One answer for each key, also for threads that ask at the same time."""

    def __init__(self, look):
        self.look = look
        self.lock = threading.Lock()
        self.locks = {}
        self.known = {}

    def __call__(self, key=None):
        with self.lock:
            lock = self.locks.setdefault(key, threading.Lock())
        with lock:
            if key not in self.known:
                self.known[key] = self.look(key)
            return self.known[key]


def is_active(user):
    return not user.get("suspended") and not user.get("archived")


def active_users(call):
    """The primary address of every active user."""
    users = paginated(call, f"{ROOT}/users", "users", customer="my_customer", maxResults=500)
    members = [user["primaryEmail"] for user in users if is_active(user)]
    # No readers would pass every check on who may see a company file.
    if not members:
        raise GoogleError("the Directory lists no active user")
    return members


def group_members(call, address):
    """Everyone in a group, nested groups expanded, under the address it lists."""
    addresses = []
    visited = {address}
    queue = [address]
    while queue:
        url = f"{ROOT}/groups/{quote(queue.pop(0))}/members"
        for member in paginated(call, url, "members", maxResults=200):
            kind = member.get("type")
            if kind in ("USER", "EXTERNAL"):
                email = member["email"]
                if member.get("status") != "SUSPENDED" and email not in addresses:
                    addresses.append(email)
            elif kind == "GROUP":
                if member["email"] not in visited:
                    visited.add(member["email"])
                    queue.append(member["email"])
            else:
                # A CUSTOMER member stands for the whole domain. An entry that
                # cannot be expanded must fail, never under-report.
                raise GoogleError(f"group {address} holds an unexpandable {kind} member")
    return addresses


class Directory:
    """One check's view of the Directory. It asks about each address once.
    `call` is None where no Directory is connected."""

    def __init__(self, call):
        self.call = call
        self._user = Once(self._look_up_user)
        self._members = Once(self._active_members)
        self._everyone = Once(lambda _: active_users(call))
        self._known = Once(lambda _: self._answers())

    @property
    def known(self):
        """False with no Directory: then no address, domain or group is the company."""
        return self.call is not None and self._known()

    def _answers(self):
        """Whether the credential may read the Directory at all."""
        try:
            self.call(f"{ROOT}/users", customer="my_customer", maxResults=1)
        except CLOSED:
            return False
        return True

    def _look_up_user(self, email):
        try:
            return self.call(f"{ROOT}/users/{quote(email)}")
        except CLOSED:
            # The Directory answers so for an address outside the Workspace.
            return None

    def active_user(self, email):
        """An active user's primary address, whichever of their addresses is given."""
        user = self._user(email.lower()) if self.known else None
        return user["primaryEmail"] if user and is_active(user) else None

    def is_account(self, email):
        """True for an account of the Workspace, also after its user left.
        Without a Directory nobody can say that an address is another company's."""
        return not self.known or self._user(email.lower()) is not None

    def everyone(self):
        return self._everyone() if self.known else []

    def active_members(self, group):
        """The people in a group, or None for a group with outside members or
        one that the Directory does not list."""
        return self._members(group.lower()) if self.known else None

    def _active_members(self, group):
        users = set()
        visited = {group}
        queue = [group]
        while queue:
            try:
                members = list(paginated(self.call, f"{ROOT}/groups/{quote(queue.pop(0))}/members", "members", maxResults=200))
            except CLOSED:
                return None
            for member in members:
                email = (member.get("email") or "").lower()
                if not email or member.get("type") not in ("USER", "GROUP"):
                    return None
                if member["type"] == "USER":
                    if member.get("status") != "SUSPENDED":
                        users.add(email)
                elif email not in visited:
                    visited.add(email)
                    queue.append(email)
        active = each(self.active_user, sorted(users))
        return None if None in active else sorted(set(active))
