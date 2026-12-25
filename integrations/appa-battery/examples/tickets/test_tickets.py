"""Runs every script of this battery as OpenAPPA does, against a stand-in for Tickets.

No key and no network: python3 -m unittest discover -s <this folder>
"""

import json
import os
import shutil
import subprocess
import sys
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

HERE = Path(__file__).parent
# A test run leaves nothing in the battery's folder. No import and no script writes bytecode there.
sys.dont_write_bytecode = True
shutil.rmtree(HERE / "__pycache__", ignore_errors=True)  # Python wrote this file's own before it ran.
ANA = {"id": 1, "email": "ana@example.com", "email_verified": True, "active": True, "guest": False}
BEN = {"id": 2, "email": "ben@example.com", "email_verified": False, "active": True, "guest": False}
GUEST = {"id": 3, "email": "guest@example.org", "email_verified": True, "active": True, "guest": True}
LEFT = {"id": 4, "email": "left@example.com", "email_verified": True, "active": False, "guest": False}
RESPONSES = {
    "/api/members?page=1": {"people": [ANA, GUEST], "next_page": 2},
    "/api/members?page=2": {"people": [BEN, LEFT]},
    "/api/members/1": ANA,
    "/api/projects/OPEN": {"access": "open"},
    "/api/projects/HR": {"access": "restricted"},
    "/api/projects/ODD": {"access": "by-invitation"},
    "/api/projects/HR/members?page=1": {"people": [ANA]},
    "/api/tickets/T-1": {"project": "HR", "shared_with": [GUEST]},
    "/api/tickets/T-1/authors": {"people": [ANA]},
    "/api/tickets/T-2": {"project": "OPEN", "shared_with": []},
    "/api/tickets/T-2/authors": {"people": [ANA, GUEST]},
    "/api/tickets/T-3/authors": {"people": []},
}
TEMPLATES = ["full-members", "project/<key>/readers", "ticket/<id>/readers"]
KEYS = {
    "ana": {**ANA, "type": "person"},
    "guest": {**GUEST, "type": "person"},
    "unverified": {**BEN, "type": "person"},
    "service": {"id": 9, "type": "service_account"},
}
# What Tickets shows to one key only.
HIDDEN = {"/api/tickets/T-1": "guest", "/api/members?page=1": "guest"}


class Tickets(BaseHTTPRequestHandler):
    def do_GET(self):
        key = self.headers.get("Authorization", "")[len("Bearer ") :]
        account = KEYS.get(key)
        body = account if self.path == "/api/me" else RESPONSES.get(self.path)
        if HIDDEN.get(self.path) == key:
            body = None
        self.send_response(401 if account is None else 302 if self.path == "/api/tickets/MOVED" else 200 if body else 404)
        self.send_header("Location", "/api/tickets/T-1")
        self.end_headers()
        self.wfile.write(json.dumps(body).encode())

    def log_message(self, *_):
        pass


class ScriptTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = ThreadingHTTPServer(("127.0.0.1", 0), Tickets)
        threading.Thread(target=cls.server.serve_forever, daemon=True).start()

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.server.server_close()

    def run_script(self, script, request=None, key="ana", person=None, shared=None, url=None):
        url = url or f"http://127.0.0.1:{self.server.server_port}"
        env = {"PATH": os.environ["PATH"], "PYTHONDONTWRITEBYTECODE": "1", "APPA_PROVIDER_TICKETS_URL": url}
        given = {
            "APPA_PROVIDER_TICKETS_TOKEN": key,
            "APPA_PRINCIPAL": person,
            "APPA_PROVIDER_TICKETS_SHARED_TOKEN": shared,
        }
        env.update({variable: value for variable, value in given.items() if value})
        return subprocess.run(
            [sys.executable, script], cwd=HERE, env=env, input=json.dumps(request), capture_output=True, text=True
        )

    def answer(self, *args, **kwargs):
        done = self.run_script(*args, **kwargs)
        self.assertEqual(done.returncode, 0, done.stderr)
        return json.loads(done.stdout)["answer"]

    def refusal(self, *args, **kwargs):
        done = self.run_script(*args, **kwargs)
        self.assertNotEqual(done.returncode, 0, done.stdout)
        self.assertEqual(done.stdout, "")
        return done.stderr


def audience(templates=TEMPLATES, **artifact):
    declaration = {"templates": templates}
    return {"version": 1, "kind": "audience", "name": "tickets", "declaration": declaration, "artifact": artifact}


def annotation(ticket_id):
    call = {"name": "mcp/tickets/get_ticket", "arguments": {"id": ticket_id}}
    declaration = {"audiences": [f"@tickets:ticket/{ticket_id}/readers"], "trust_ranks": ["suspicious"]}
    artifact = {"args": call, "context": {}}
    return {
        "version": 1,
        "kind": "annotation",
        "name": "tickets.ticket-label",
        "declaration": declaration,
        "artifact": artifact,
    }


class Readers(ScriptTest):
    def members(self, selector, key="ana", person="ana@example.com", **given):
        return self.answer("readers-multi-user.py", audience(selector=selector), key=key, person=person, **given)[
            "members"
        ]

    def test_members_are_active_people_who_are_no_guests(self):
        # An address Tickets has not verified could be someone else's.
        self.assertEqual(self.members("full-members"), ["ana@example.com", "tickets:2"])

    def test_a_restricted_ticket_is_read_by_its_project_and_the_people_it_is_shared_with(self):
        self.assertEqual(self.members("ticket/T-1/readers"), ["ana@example.com", "guest@example.org"])
        self.assertEqual(self.members("project/OPEN/readers"), ["ana@example.com", "tickets:2"])
        # For OpenAPPA, another spelling is another reader.
        self.assertEqual(self.members("full-members", person="Ana@Example.com"), ["Ana@Example.com", "tickets:2"])

    def test_a_member_id_becomes_the_person_behind_it(self):
        self.assertEqual(
            self.answer("readers-multi-user.py", audience(member="tickets:1")), {"principal": "ana@example.com"}
        )
        self.assertEqual(self.answer("readers-multi-user.py", audience(member="github:1")), {"principal": None})

    def test_what_the_script_cannot_know_gets_no_answer(self):
        cases = ("ticket/NONE/readers", "project/ODD/readers", "ticket/MOVED/readers", "ticket/../readers", "viewer")
        for selector in cases:
            with self.subTest(selector):
                self.refusal("readers-multi-user.py", audience(selector=selector))

    def test_each_person_is_asked_for_with_their_own_key(self):
        guest = {"key": "guest", "person": "guest@example.org"}
        self.assertEqual(self.members("project/HR/readers"), ["ana@example.com"])
        self.assertEqual(self.members("project/HR/readers", **guest), ["ana@example.com"])
        # Tickets does not show T-1 to the guest, so the guest's session gets no answer.
        self.assertEqual(self.members("ticket/T-1/readers"), ["ana@example.com", "guest@example.org"])
        self.refusal("readers-multi-user.py", audience(selector="ticket/T-1/readers"), **guest)

    def test_the_key_of_another_account_is_refused(self):
        for key in ("guest", "unverified", "service"):
            with self.subTest(key):
                refusal = self.refusal(
                    "readers-multi-user.py", audience(selector="full-members"), key=key, person="ana@example.com"
                )
                self.assertIn("another account", refusal)

    def test_the_shared_key_lists_the_members_and_never_opens_a_ticket_for_a_person(self):
        guest = {"key": "guest", "person": "guest@example.org", "shared": "service"}
        self.assertEqual(self.members("full-members", **guest), ["ana@example.com", "tickets:2"])
        self.refusal("readers-multi-user.py", audience(selector="ticket/T-1/readers"), **guest)

    def test_a_shared_key_alone_asks_everything_and_must_be_a_service_accounts(self):
        self.assertEqual(
            self.members("ticket/T-1/readers", key=None, shared="service"), ["ana@example.com", "guest@example.org"]
        )
        refusal = self.refusal("readers-multi-user.py", audience(selector="full-members"), key=None, shared="guest")
        self.assertIn("belongs to a person", refusal)

    def test_one_person_is_the_viewer_of_their_own_key(self):
        request = audience(templates=["viewer", *TEMPLATES], selector="viewer")
        self.assertEqual(self.answer("readers.py", request), {"members": ["ana@example.com"]})

    def test_a_policy_that_declares_other_templates_is_refused_before_the_key_is_read(self):
        refusal = self.refusal("readers.py", audience(selector="full-members"), key=None)
        self.assertIn("the policy declares", refusal)


class Label(ScriptTest):
    def delta(self, ticket_id):
        return self.answer("label_ticket.py", annotation(ticket_id))["delta"]

    def test_only_a_ticket_that_members_alone_wrote_keeps_the_trust(self):
        self.assertEqual(self.delta("T-1"), {"audience": ["@tickets:ticket/T-1/readers"]})
        for ticket_id in ("T-2", "T-3"):  # A guest wrote in it; no author is known.
            self.assertEqual(self.delta(ticket_id)["trust"], "suspicious")

    def test_an_unknown_ticket_gets_no_label(self):
        self.refusal("label_ticket.py", annotation("NONE"))


class Check(ScriptTest):
    def status(self, key, **given):
        done = self.run_script("check.py", key=key, **given)
        self.assertEqual(done.returncode, 0, done.stderr)
        return json.loads(done.stdout)["reason"]

    def test_the_status_says_what_to_fix(self):
        self.assertEqual(self.status("ana"), "verified")
        self.assertEqual(self.status(None), "missing_credential")
        self.assertEqual(self.status("wrong"), "invalid_credential")
        self.assertEqual(self.status("ana", url="tickets.example.com"), "provider_unavailable")

    def test_a_person_can_connect_only_their_own_key(self):
        self.assertEqual(self.status("ana", person="ana@example.com"), "verified")
        self.assertEqual(self.status("ana", person="Ana@Example.com"), "verified")
        self.assertEqual(self.status("guest", person="ana@example.com"), "other_account")
        self.assertEqual(self.status("ana", person="ana@example.com", shared="service"), "verified")
        self.assertEqual(self.status("ana", person="ana@example.com", shared="guest"), "other_account")
        self.assertEqual(self.status(None, shared="service"), "verified")


if __name__ == "__main__":
    unittest.main()
