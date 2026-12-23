"""Cross-battery acceptance: the member id an audience source reports is
the reader. Two providers that attest the same address report the same
reader, so their audiences merge on it; a member without an attested
address is its provider-qualified id, which merges with nothing. These
tests pin the members the real scripts emit from recorded provider
payloads, with no network.
"""

import importlib.util
from pathlib import Path
import sys
import unittest


def load_script(battery):
    script = Path(__file__).parent / battery / "audience-source.py"
    spec = importlib.util.spec_from_file_location(f"{battery.replace('-', '_')}_audience_source", script)
    module = importlib.util.module_from_spec(spec)
    # A script imports the modules beside it.
    sys.path.insert(0, str(script.parent))
    try:
        spec.loader.exec_module(module)
    finally:
        sys.path.remove(str(script.parent))
    return module


SLACK = load_script("slack")
GITHUB = load_script("github")
WORKSPACE = load_script("google-workspace")


def fixture_api(responses):
    remaining = list(responses)

    def call(first, **params):
        for index, (fixture_first, fixture_params, response) in enumerate(remaining):
            if fixture_first == first and fixture_params == params:
                remaining.pop(index)
                if isinstance(response, Exception):
                    raise response
                return response
        raise AssertionError(f"unexpected call {first} {params}")

    return call


def workspace_viewer(address):
    def google(url, **_):
        if url.endswith("/userinfo"):
            return {"email": address, "email_verified": True, "hd": "corp.com"}
        return {"user": {"emailAddress": address}}

    request = {
        "version": 1,
        "kind": "audience",
        "name": "google-workspace",
        "declaration": {"templates": WORKSPACE.SINGLE_USER},
        "artifact": {"selector": "viewer"},
    }
    environ = {"APPA_PROVIDER_GOOGLE_WORKSPACE_TOKEN": "ya29.fixture"}
    return WORKSPACE.respond(request, environ, lambda *_: google)["members"][0]


class CrossBatteryReaderTests(unittest.TestCase):
    def test_workspace_and_slack_attesting_the_same_address_report_the_same_reader(self):
        workspace = workspace_viewer("alice@corp.com")
        slack = SLACK.answer(
            fixture_api(
                [
                    ("auth.test", {}, {"ok": True, "user_id": "U012345", "team_id": "T1"}),
                    (
                        "users.info",
                        {"user": "U012345"},
                        {
                            "ok": True,
                            "user": {
                                "id": "U012345",
                                "profile": {"email": "alice@corp.com"},
                                "is_email_confirmed": True,
                            },
                        },
                    ),
                ]
            ),
            {"selector": "viewer"},
        )["members"][0]

        self.assertEqual(workspace, "alice@corp.com")
        self.assertEqual(slack, workspace)

    def test_a_personal_github_address_stays_distinct_from_the_corporate_one(self):
        github = GITHUB.answer(
            fixture_api(
                [
                    ("/user", {}, {"login": "alice", "type": "User"}),
                    ("/user/emails", {}, [{"email": "alice@gmail.com", "primary": True, "verified": True}]),
                ]
            ),
            {"selector": "viewer"},
        )["members"][0]
        workspace = workspace_viewer("alice@corp.com")

        self.assertEqual(github, "alice@gmail.com")
        self.assertEqual(workspace, "alice@corp.com")

    def test_a_member_without_an_attested_address_is_its_qualified_id(self):
        slack = SLACK.answer(
            fixture_api(
                [
                    ("auth.test", {}, {"ok": True, "user_id": "U9", "team_id": "T1"}),
                    ("users.info", {"user": "U9"}, {"ok": True, "user": {"id": "U9", "profile": {}}}),
                ]
            ),
            {"selector": "viewer"},
        )["members"][0]
        github = GITHUB.answer(
            fixture_api(
                [
                    ("/user", {}, {"login": "alice", "type": "User"}),
                    ("/user/emails", {}, GITHUB.Forbidden("/user/emails")),
                ]
            ),
            {"selector": "viewer"},
        )["members"][0]

        self.assertEqual(slack, "slack:U9")
        self.assertEqual(github, "github:alice")


if __name__ == "__main__":
    unittest.main()
