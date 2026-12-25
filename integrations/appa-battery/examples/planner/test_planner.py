"""Runs the script of this battery as OpenAPPA does, against a stand-in for Planner.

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
from urllib.parse import parse_qs, urlsplit

HERE = Path(__file__).parent
# A test run leaves nothing in the battery's folder. No import and no script writes bytecode there.
sys.dont_write_bytecode = True
shutil.rmtree(HERE / "__pycache__", ignore_errors=True)  # Python wrote this file's own before it ran.
ANA, BEN = "ana@corp.example", "ben@corp.example"
# Each event with the people who are invited. Planner shows it to nobody else.
EVENTS = {"/api/events/E-1": [ANA, "guest@other.example"], "/api/events/E-2": [BEN]}


class Planner(BaseHTTPRequestHandler):
    def do_GET(self):
        key = self.headers.get("Authorization", "")[len("Bearer ") :]
        url = urlsplit(self.path)
        person = {"ana": ANA, "company": parse_qs(url.query).get("act_as", [None])[0]}.get(key)
        if key == "deaf":  # It acts for the company, whatever it is asked.
            person = BEN
        invited = EVENTS.get(url.path, [])
        body = {"asked_as": person, "email": person, "invited": [{"email": address} for address in invited]}
        known = url.path == "/api/me" or (person or "").lower() in invited
        self.send_response(401 if person is None else 200 if known else 404)
        self.end_headers()
        self.wfile.write(json.dumps(body).encode())

    def log_message(self, *_):
        pass


class Readers(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = ThreadingHTTPServer(("127.0.0.1", 0), Planner)
        threading.Thread(target=cls.server.serve_forever, daemon=True).start()

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.server.server_close()

    def ask(self, selector, person=None, **keys):
        env = {"PATH": os.environ["PATH"], "PYTHONDONTWRITEBYTECODE": "1"}
        env["APPA_PROVIDER_PLANNER_URL"] = f"http://127.0.0.1:{self.server.server_port}"
        env.update({f"APPA_PROVIDER_PLANNER_{name}": key for name, key in keys.items()})
        if person:
            env["APPA_PRINCIPAL"] = person
        request = {
            "version": 1,
            "kind": "audience",
            "name": "planner",
            "declaration": {"templates": [*([] if person else ["viewer"]), "event/<id>/readers"]},
            "artifact": {"selector": selector},
        }
        done = subprocess.run(
            [sys.executable, "readers.py"], cwd=HERE, env=env, input=json.dumps(request), capture_output=True, text=True
        )
        return json.loads(done.stdout)["answer"]["members"] if done.returncode == 0 else None

    def test_one_person_asks_with_their_own_key(self):
        self.assertEqual(self.ask("viewer", TOKEN="ana"), [ANA])
        self.assertEqual(self.ask("event/E-1/readers", TOKEN="ana"), [ANA, "guest@other.example"])

    def test_the_company_key_shows_each_person_only_their_own_events(self):
        self.assertEqual(self.ask("event/E-1/readers", ANA, COMPANY_KEY="company"), [ANA, "guest@other.example"])
        self.assertIsNone(self.ask("event/E-1/readers", BEN, COMPANY_KEY="company"))
        self.assertEqual(self.ask("event/E-2/readers", BEN, COMPANY_KEY="company"), [BEN])

    def test_the_person_keeps_the_name_that_openappa_uses(self):
        self.assertEqual(self.ask("event/E-2/readers", "Ben@Corp.example", COMPANY_KEY="company"), ["Ben@Corp.example"])

    def test_the_company_key_never_asks_without_a_person(self):
        self.assertIsNone(self.ask("event/E-2/readers", COMPANY_KEY="company"))
        self.assertIsNone(self.ask("event/E-2/readers", ANA, COMPANY_KEY="deaf"))
        self.assertIsNone(self.ask("event/E-1/readers", ANA, TOKEN="ana"))


if __name__ == "__main__":
    unittest.main()
