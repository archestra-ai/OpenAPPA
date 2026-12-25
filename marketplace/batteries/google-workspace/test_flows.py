import io
import json
from pathlib import Path
import sys
import unittest
import unittest.mock

FOLDER = Path(__file__).resolve().parent
sys.path.insert(0, str(FOLDER))
import test_drive_readers as base  # noqa: E402
from google_client import GoogleError, SignInRefused  # noqa: E402
from test_fake_google import ALICE, Google, doc, domain, user  # noqa: E402
from test_trust import ask as ask_with_trust  # noqa: E402

BOB, CAROL, EVE = "bob@corp.com", "carol@corp.com", "eve@partner.com"
KEY = "checks@project.iam.gserviceaccount.com"
ME = user(ALICE, "owner")


class OwnerTests(unittest.TestCase):
    """Google lists who can open a file only to the people who can change it.
    A service account that may act for the company's people asks as the owner."""

    def ask(self, tool, arguments, owner, grants, delegates=True, revisers=()):
        key = json.dumps({"type": "service_account", "client_email": KEY, "private_key": "", "subject": "admin@corp.com"})
        facts = {"F": {**doc(), "owners": [{"emailAddress": owner}]}}
        self.asked_as = []

        def access_token(credential, scopes, who=None, timeout=None):
            self.asked_as.append(who)
            if who == owner and not delegates:
                raise SignInRefused("may not act for this person")
            return who

        # The person can only view the file, so Drive lists nothing for them.
        seen = {
            ALICE: Google({"F": None, "T": [ME, user(BOB)]}, facts=facts, documents={"F": {}}, revisions={"F": None}),
            owner: Google({"F": grants}, me=owner, facts=facts, revisions={"F": list(revisers)}),
            "admin@corp.com": Google({}),
        }
        consult = base.consult(tool, arguments)
        consult["declaration"]["trust_ranks"] = ["suspicious", "trusted"]
        environ = {"APPA_PROVIDER_GOOGLE_WORKSPACE_DIRECTORY": key, "APPA_PRINCIPAL": ALICE}
        with unittest.mock.patch("connections.access_token", access_token):
            return base.SCRIPT.respond(consult, environ, lambda token, _: seen[token], True)

    def test_the_key_asks_as_a_colleague_who_owns_the_file(self):
        grants = [user(BOB, "owner"), user(ALICE, "reader"), user(CAROL, "reader")]
        delta = self.ask("read_file_content", {"fileId": "F"}, BOB, grants)["delta"]
        self.assertEqual(delta, {"audience": base.file("F")})
        self.assertIn(BOB, self.asked_as)
        # Somebody outside can change the file, which the owner's list shows.
        shared = [*grants, user(EVE)]
        self.assertEqual(self.ask("read_file_content", {"fileId": "F"}, BOB, shared)["delta"]["trust"], "suspicious")
        revised = self.ask("read_file_content", {"fileId": "F"}, BOB, grants, revisers=[BOB, EVE])
        self.assertEqual(revised["delta"]["trust"], "suspicious")

    def test_a_file_stays_with_the_person_where_nobody_can_ask_as_its_owner(self):
        grants = [user(EVE, "owner"), user(ALICE, "reader")]
        outside = self.ask("read_file_content", {"fileId": "F"}, EVE, grants)["delta"]
        self.assertEqual(outside, {"audience": ["self"], "trust": "suspicious"})
        self.assertNotIn(EVE, self.asked_as)
        grants = [user(BOB, "owner"), user(ALICE, "reader")]
        refused = self.ask("read_file_content", {"fileId": "F"}, BOB, grants, delegates=False)["delta"]
        self.assertEqual(refused, {"audience": ["self"]})

    def test_an_error_of_the_owners_call_fails_the_check(self):
        grants = [user(BOB, "owner"), user(ALICE, "reader"), user(EVE)]
        with unittest.mock.patch.object(Google, "__call__", self.failing(Google.__call__)), self.assertRaises(GoogleError):
            self.ask("read_file_content", {"fileId": "F"}, BOB, grants)

    @staticmethod
    def failing(call):
        """Google as it is, but the owner's requests for one file's list of people fail."""

        def answer(google, url, **params):
            if google.me == BOB and url.endswith("/permissions"):
                raise GoogleError("GET failed: 503")
            return call(google, url, **params)

        return answer

    def test_a_person_with_their_own_sign_in_asks_as_nobody_else(self):
        google = Google({"F": None}, facts={"F": {"owners": [{"emailAddress": BOB}]}})
        self.assertEqual(base.read(google), ["self"])


class CommentTests(unittest.TestCase):
    def test_a_reply_needs_data_that_the_readers_of_the_file_may_see(self):
        for grants, needs in [([ME], ["self"]), ([ME, user(EVE, "commenter")], base.file("F")), ([ME, domain("corp.com")], base.COMPANY)]:
            for tool, arguments in [
                ("add_comment_reply", {"commentId": "c1", "replyContent": "Thanks, noted."}),
                ("resolve_comment_thread", {"commentId": "c1", "operation": "RESOLVE"}),
            ]:
                with self.subTest(tool=tool, grants=grants):
                    answer = ask_with_trust(Google({"F": grants}), tool, {"fileId": "F", **arguments})
                    self.assertEqual(base.needed(answer), needs)
                    self.assertEqual(answer["requires"]["trust"], "trusted")

    def test_a_reply_that_names_somebody_who_cannot_open_the_file_needs_public_data(self):
        google = Google({"F": [ME, user(BOB)]})
        reply = lambda text: {"fileId": "F", "commentId": "c1", "replyContent": text}  # noqa: E731
        self.assertEqual(base.needed(ask_with_trust(google, "add_comment_reply", reply("+bob@corp.com please check"))), base.file("F"))
        self.assertEqual(base.needed(ask_with_trust(google, "add_comment_reply", reply("+eve@partner.com please check"))), "public")
        # A reply that names nobody goes to the readers of the file, also where no list names them.
        closed = Google({"F": [ME]}, facts={"F": {"copyRequiresWriterPermission": True}})
        self.assertEqual(base.needed(ask_with_trust(closed, "add_comment_reply", reply("Thanks."))), ["self"])

    def test_the_answer_holds_the_comments_of_the_file(self):
        outsider = Google({"F": [ME, user(EVE, "commenter")]})
        answer = ask_with_trust(outsider, "add_comment_reply", {"fileId": "F", "commentId": "c1", "replyContent": "ok"})
        # The people who only view a file do not see its comments, so the list of its readers does not say who does.
        self.assertEqual(answer["delta"], {"audience": ["self"], "trust": "suspicious"})
        inside = Google({"F": [ME, user(BOB, "commenter")]})
        answer = ask_with_trust(inside, "resolve_comment_thread", {"fileId": "F", "commentId": "c1", "operation": "RESOLVE"})
        self.assertEqual(answer["delta"], {"audience": ["self"]})


class RefusalTests(unittest.TestCase):
    def test_a_file_that_the_person_cannot_open_refuses_the_call_and_names_the_argument(self):
        google = Google({"F": [ME]})
        for tool, arguments, named in [
            ("read_file_content", {"fileId": "typo"}, "fileId"),
            ("update_file", {"fileId": "typo", "title": "x"}, "fileId"),
            ("read_doc", {"documentId": "typo"}, "documentId"),
            ("update_values", {"spreadsheetId": "typo", "range": "A1", "values": [["x"]]}, "spreadsheetId"),
            ("read_presentation", {"presentationId": "typo"}, "presentationId"),
        ]:
            with self.subTest(tool=tool), self.assertRaises(base.SCRIPT.Refusal) as refusal:
                base.ask(google, tool, arguments)
            self.assertEqual(refusal.exception.arguments, [named])

    def test_the_script_tells_the_agent_which_argument_to_change(self):
        consult = base.consult("read_file_content", {"fileId": "typo"})
        answer = io.StringIO()
        with unittest.mock.patch.object(base.SCRIPT, "rest_api", lambda *_: Google({})), unittest.mock.patch(
            "sys.stdin", io.StringIO(json.dumps(consult))
        ), unittest.mock.patch("sys.stdout", answer), unittest.mock.patch.dict(
            "os.environ", {base.SCRIPT_TOKEN: "ya29.fixture"}
        ), unittest.mock.patch("sys.stderr", io.StringIO()):
            base.SCRIPT.respond.__defaults__ = (lambda *_: Google({}), False)
            try:
                base.SCRIPT.main()
            finally:
                base.SCRIPT.respond.__defaults__ = (base.SCRIPT.rest_api, False)
        self.assertEqual(json.loads(answer.getvalue()), {"version": 1, "refusal": {"retry": "revise", "arguments": ["fileId"]}})


if __name__ == "__main__":
    unittest.main()
