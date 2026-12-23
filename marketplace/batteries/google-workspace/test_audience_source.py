import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

FOLDER = Path(__file__).resolve().parent
sys.path.insert(0, str(FOLDER))
from test_fake_google import ALICE, Google, domain, group, link, user  # noqa: E402
from google_client import NotFound  # noqa: E402

SPEC = importlib.util.spec_from_file_location("audience_source", FOLDER / "audience-source.py")
SOURCE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(SOURCE)

TOKEN = "APPA_PROVIDER_GOOGLE_WORKSPACE_TOKEN"
DIRECTORY = "APPA_PROVIDER_GOOGLE_WORKSPACE_DIRECTORY"
GMAIL = {"users": None, "me": "ann@gmail.com", "hd": None}


def request(artifact, templates=SOURCE.SINGLE_USER, **overrides):
    return {
        "version": 1,
        "kind": "audience",
        "name": "google-workspace",
        "declaration": {"templates": templates},
        "artifact": artifact,
        **overrides,
    }


def ask(google, **artifact):
    return SOURCE.respond(request(artifact), {TOKEN: "ya29.fixture"}, lambda *_: google)


class SelectorTests(unittest.TestCase):
    def test_viewer_is_the_person_who_signed_in(self):
        self.assertEqual(ask(Google({}), selector="viewer"), {"members": [ALICE]})
        self.assertEqual(ask(Google({}, **GMAIL), selector="viewer"), {"members": ["ann@gmail.com"]})

    def test_full_members_are_the_active_accounts(self):
        users = {ALICE: {}, "gone@corp.com": {"suspended": True}, "old@corp.com": {"archived": True}, "bob@corp.com": {}}
        self.assertEqual(ask(Google({}, users=users), selector="full-members"), {"members": [ALICE, "bob@corp.com"]})
        with self.assertRaises(RuntimeError):
            ask(Google({}, users={"gone@corp.com": {"suspended": True}}), selector="full-members")

    def test_a_group_expands_nested_groups_and_keeps_outsiders(self):
        groups = {
            "finance@corp.com": [
                {"type": "USER", "email": ALICE, "status": "ACTIVE"},
                {"type": "USER", "email": "auditor@consulting.com"},
                {"type": "USER", "email": "gone@corp.com", "status": "SUSPENDED"},
                {"type": "GROUP", "email": "leads@corp.com"},
            ],
            "leads@corp.com": [{"type": "USER", "email": "bob@corp.com"}, {"type": "GROUP", "email": "finance@corp.com"}],
            "empty@corp.com": [],
            "all@corp.com": [{"type": "CUSTOMER", "id": "C1"}],
        }
        google = Google({}, groups=groups)
        self.assertEqual(
            ask(google, selector="group/finance@corp.com"), {"members": [ALICE, "auditor@consulting.com", "bob@corp.com"]}
        )
        self.assertEqual(ask(google, selector="group/empty@corp.com"), {"members": []})
        # A list that is not whole is no answer.
        with self.assertRaises(RuntimeError):
            ask(google, selector="group/all@corp.com")
        with self.assertRaises(NotFound):
            ask(google, selector="group/typo@corp.com")

    def test_the_readers_of_a_file_are_the_people_and_links_it_is_shared_with(self):
        me = user("ann@gmail.com", "owner")
        google = Google({"F": [me, user("sam@example.com")], "L": [me, link()], "H": None}, **GMAIL)
        self.assertEqual(sorted(ask(google, selector="file/F")["members"]), ["ann@gmail.com", "sam@example.com"])
        self.assertEqual(sorted(ask(google, selector="file/L")["members"]), ["ann@gmail.com", "google-workspace:link-L"])

    def test_a_file_that_drive_stops_listing_has_a_reader_that_no_private_data_may_reach(self):
        me, guest = user("ann@gmail.com", "owner"), user("sam@example.com")
        files = {"H": None, "E": [], "P": [me, guest, link(view="published")], "C": [me, guest]}
        google = Google(files, facts={"C": {"copyRequiresWriterPermission": True}}, **GMAIL)
        for name in ["H", "E", "P", "C", "gone"]:
            with self.subTest(name=name):
                # The person stays a reader, so a session that read the file goes on.
                members = ask(google, selector=f"file/{name}")["members"]
                self.assertEqual(members, ["ann@gmail.com", f"google-workspace:unlisted-{name}"])
        self.assertEqual(ask(google, member="google-workspace:unlisted-H"), {"principal": None})

    def test_a_company_and_an_outside_group_are_readers_of_a_file(self):
        grants = [user(ALICE, "owner"), domain("corp.com"), domain("partner.com"), group("crew@partner.com")]
        members = ask(Google({"F": grants}), selector="file/F")["members"]
        for expected in [ALICE, "bob@corp.com", "carol@corp.com", "google-workspace:domain-partner.com", "google-workspace:group-crew@partner.com"]:
            self.assertIn(expected, members)

    def test_an_unserved_selector_is_refused(self):
        for selector in ["members", "group/", "file/", "viewer/extra", ""]:
            with self.subTest(selector=selector), self.assertRaises(ValueError):
                ask(Google({}), selector=selector)


class MemberTests(unittest.TestCase):
    def test_a_member_resolves_to_the_accounts_primary_address(self):
        google = Google({})
        self.assertEqual(ask(google, member=f"google-workspace:{ALICE}"), {"principal": ALICE})
        self.assertEqual(ask(google, member="google-workspace:ghost@partner.com"), {"principal": None})
        # A link is no user, so nobody is asked about it.
        google.asked.clear()
        self.assertEqual(ask(google, member="google-workspace:link-F"), {"principal": None})
        # A group is no user, also where a user's address looks like the group's name.
        named = Google({}, users={"group-crew@corp.com": {}})
        self.assertEqual(ask(named, member="google-workspace:group-crew@corp.com"), {"principal": None})
        self.assertEqual(google.asked, [])

    def test_a_foreign_or_bare_member_is_refused(self):
        for member in ["slack:U1", "google-workspace:", ALICE, ""]:
            with self.subTest(member=member), self.assertRaises(ValueError):
                ask(Google({}), member=member)


class ScriptTests(unittest.TestCase):
    def run_script(self, body, script="audience-source.py", **environ):
        with tempfile.TemporaryDirectory() as home:
            environ = {"HOME": home, "PATH": home, "PYTHONDONTWRITEBYTECODE": "1", **environ}
            return subprocess.run([sys.executable, str(FOLDER / script)], input=json.dumps(body), capture_output=True, text=True, env=environ)

    def test_a_foreign_envelope_is_refused(self):
        for changed in [{"version": 2}, {"kind": "annotation"}, {"name": "slack"}]:
            result = self.run_script(request({"selector": "viewer"}, **changed), **{TOKEN: "ya29-fixture"})
            self.assertEqual((result.returncode, result.stdout), (1, ""), result.stderr)

    def test_a_foreign_declaration_is_refused_before_the_credential_is_read(self):
        served = SOURCE.SINGLE_USER
        for templates in [served + ["channel/<id>"], served[1:], [], served[::-1]]:
            result = self.run_script(request({"selector": "viewer"}, templates))
            self.assertEqual((result.returncode, result.stdout), (2, ""), result.stderr)

    def test_without_a_sign_in_nobody_is_listed(self):
        result = self.run_script(request({"selector": "viewer"}))
        self.assertEqual(result.returncode, 1)
        self.assertIn("sign_in.py", result.stderr)

    def test_a_shared_host_names_the_person_and_keeps_the_two_keys_apart(self):
        script = "audience-source-multi-user.py"
        ask = lambda selector, **environ: self.run_script(request({"selector": selector}, SOURCE.MULTI_USER), script, **environ)  # noqa: E731
        self.assertIn("names no collection", ask("viewer", **{TOKEN: "x", "APPA_PRINCIPAL": ALICE}).stderr)
        # A person's own sign-in does not stand in for the company's key, or the other way round.
        self.assertIn(DIRECTORY, ask("full-members", **{TOKEN: "x", "APPA_PRINCIPAL": ALICE}).stderr)
        self.assertIn("no Google login is set", ask("file/F", **{DIRECTORY: "x", "APPA_PRINCIPAL": ALICE}).stderr)
        self.assertIn("names no person", ask("file/F", **{TOKEN: "x"}).stderr)
        self.assertEqual(self.run_script(request({"selector": "viewer"}), script).returncode, 2)


if __name__ == "__main__":
    unittest.main()
