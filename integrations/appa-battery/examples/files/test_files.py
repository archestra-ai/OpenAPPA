"""Runs the scripts of this battery as OpenAPPA does, against a stand-in for Files.

No key and no network: python3 -m unittest discover -s <this folder>
"""

import json
import os
import subprocess
import sys
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

HERE = Path(__file__).parent
KEYS = {
    "ana-home": {"email": "ana@home.example", "kind": "personal"},
    "ana-work": {"email": "ana@corp.example", "kind": "company"},
    "ben-work": {"email": "ben@corp.example", "kind": "company"},
    "odd": {"email": "ana@odd.example", "kind": "robot"},
}
RESPONSES = {
    "/api/files/F-1/people?page=1": {"people": [{"email": "Ana@Home.example"}], "next_page": 2},
    "/api/files/F-1/people?page=2": {"people": [{"email": "guest@other.example"}]},
}


class Files(BaseHTTPRequestHandler):
    def do_GET(self):
        account = KEYS.get(self.headers.get("Authorization", "")[len("Bearer ") :])
        body = account if self.path == "/api/me" else RESPONSES.get(self.path)
        self.send_response(401 if account is None else 200 if body else 404)
        self.end_headers()
        self.wfile.write(json.dumps(body).encode())

    def log_message(self, *_):
        pass


class Scripts(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = ThreadingHTTPServer(("127.0.0.1", 0), Files)
        threading.Thread(target=cls.server.serve_forever, daemon=True).start()

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.server.server_close()

    def run_script(self, script, key, person=None, selector="file/F-1/readers"):
        env = {"PATH": os.environ["PATH"], "APPA_PROVIDER_FILES_URL": f"http://127.0.0.1:{self.server.server_port}"}
        given = {"APPA_PROVIDER_FILES_TOKEN": key, "APPA_PRINCIPAL": person}
        env.update({variable: value for variable, value in given.items() if value})
        templates = ["file/<id>/readers"] if person else ["viewer", "file/<id>/readers"]
        request = {
            "version": 1,
            "kind": "audience",
            "name": "files",
            "declaration": {"templates": templates},
            "artifact": {"selector": selector},
        }
        return subprocess.run(
            [sys.executable, script], cwd=HERE, env=env, input=json.dumps(request), capture_output=True, text=True
        )

    def members(self, *args, **kwargs):
        done = self.run_script("readers.py", *args, **kwargs)
        self.assertEqual(done.returncode, 0, done.stderr)
        return json.loads(done.stdout)["answer"]["members"]

    def refusal(self, *args, **kwargs):
        done = self.run_script("readers.py", *args, **kwargs)
        self.assertNotEqual(done.returncode, 0, done.stdout)
        self.assertEqual(done.stdout, "")
        return done.stderr

    def test_one_person_is_the_account_that_they_use(self):
        self.assertEqual(self.members("ana-home", selector="viewer"), ["ana@home.example"])
        self.assertEqual(self.members("ana-home"), ["ana@home.example", "guest@other.example"])

    def test_a_personal_account_counts_as_the_person_who_connected_it(self):
        self.assertEqual(self.members("ana-home", "ana@corp.example"), ["ana@corp.example", "guest@other.example"])

    def test_a_company_account_must_be_the_persons_own(self):
        self.members("ana-work", "Ana@Corp.example")
        for key in ("ben-work", "odd"):
            with self.subTest(key):
                self.assertIn("another person", self.refusal(key, "ana@corp.example"))

    def test_what_the_script_cannot_know_gets_no_answer(self):
        self.refusal(None, "ana@corp.example")
        self.refusal("wrong", "ana@corp.example")
        for selector in ("viewer", "file/NONE/readers", "file/../readers", "folder/F-1/readers"):
            with self.subTest(selector):
                self.refusal("ana-home", "ana@corp.example", selector=selector)

    def test_the_check_says_what_to_fix(self):
        for key, person, reason in (
            ("ana-home", None, "verified"),
            ("ana-home", "ana@corp.example", "verified"),
            ("ben-work", "ana@corp.example", "other_account"),
            ("wrong", None, "invalid_credential"),
            (None, None, "missing_credential"),
        ):
            with self.subTest(reason=reason, person=person):
                self.assertEqual(json.loads(self.run_script("check.py", key, person).stdout)["reason"], reason)


if __name__ == "__main__":
    unittest.main()
