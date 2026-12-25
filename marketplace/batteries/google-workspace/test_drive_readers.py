import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
try:
    import tomllib
except ImportError:  # Python before 3.11
    tomllib = None
import unittest
import unittest.mock

FOLDER = Path(__file__).resolve().parent
sys.path.insert(0, str(FOLDER))
from test_fake_google import ALICE, Google, doc, domain, group, link, user  # noqa: E402
from check import check_shared  # noqa: E402
from connections import Connections  # noqa: E402
from drive_sharing import DRIVE, USERINFO  # noqa: E402
from google_client import GoogleError, SignInRefused  # noqa: E402

SPEC = importlib.util.spec_from_file_location("drive_readers", FOLDER / "drive-readers.py")
SCRIPT = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(SCRIPT)

GMAIL = {"users": None, "me": "ann@gmail.com", "hd": None}
COMPANY = ["@google-workspace:full-members"]
READS = {"read_file_content", "download_file_content"}
ANNOTATOR = {
    **dict.fromkeys(["read_file_content", "download_file_content", "update_file", "upload_file_revision"], SCRIPT.FILE),
    **dict.fromkeys(["create_file", "copy_file"], SCRIPT.TARGET),
    "search_files": SCRIPT.SEARCH,
    **dict.fromkeys(["read_doc", "update_doc"], SCRIPT.DOCUMENT),
    **dict.fromkeys(["get_values", "get_spreadsheet", "update_values", "update_spreadsheet"], SCRIPT.SPREADSHEET),
    **dict.fromkeys(["read_presentation", "read_slide_page", "update_presentation"], SCRIPT.PRESENTATION),
    "copy_sheet_to_another_spreadsheet": SCRIPT.TARGET,
}
EDITORS = {SCRIPT.DOCUMENT: "documentId", SCRIPT.SPREADSHEET: "spreadsheetId", SCRIPT.PRESENTATION: "presentationId"}


def consult(tool, arguments, hint=None, audiences=None):
    name = ANNOTATOR.get(tool, SCRIPT.ACCOUNT)
    file_id = arguments.get(EDITORS.get(name, "fileId"))
    allowed = ["self"] if name == SCRIPT.SEARCH else ["self", *COMPANY, f"@google-workspace:file/{file_id}"]
    return {
        "version": 1,
        "kind": "annotation",
        "name": name,
        "declaration": {"audiences": audiences or allowed, **({"hint": hint} if hint else {})},
        "artifact": {"args": {"name": f"mcp/google-workspace/{tool}", "arguments": arguments}, "context": {}},
    }


def ask(google, tool, arguments, hint=None, audiences=None, shared=False, **environ):
    environ = {SCRIPT_TOKEN: "ya29.fixture", **environ}
    return SCRIPT.respond(consult(tool, arguments, hint, audiences), environ, lambda *_: google, shared)


SCRIPT_TOKEN = "APPA_PROVIDER_GOOGLE_WORKSPACE_TOKEN"


def read(google, file_id="F", tool="read_file_content", **arguments):
    return ask(google, tool, {"fileId": file_id, **arguments})["delta"]["audience"]


def needed(answer):
    return answer["requires"]["audience"]["contains"]


def file(name):
    return [f"@google-workspace:file/{name}"]


class ReadTests(unittest.TestCase):
    def test_a_file_enters_at_the_people_who_can_open_it(self):
        me = user(ALICE, "owner")
        for grants, expected in [
            ([me], ["self"]),
            ([me, user("bob@corp.com")], file("F")),
            ([me, user("guest@partner.com", "reader")], file("F")),
            ([me, group("team@corp.com")], file("F")),
            ([me, domain("corp.com")], COMPANY),
            ([me, domain("partner.com")], file("F")),
            ([me, link()], file("F")),
            ([me, link(allowFileDiscovery=True)], "public"),
            ([me, user("gone@partner.com", deleted=True)], ["self"]),
            # Drive lists sharing to those who may change it.
            (None, ["self"]),
        ]:
            with self.subTest(grants=grants):
                self.assertEqual(read(Google({"F": grants})), expected)

    def test_a_personal_account_needs_no_company(self):
        me = user("ann@gmail.com", "owner")
        for grants, expected in [
            ([me], ["self"]),
            ([me, user("sam@example.com")], file("F")),
            ([me, link()], file("F")),
            ([me, link(allowFileDiscovery=True)], "public"),
            # A file in somebody else's Drive that she may edit.
            ([user("ann@gmail.com"), user("sam@example.com", "owner")], file("F")),
            (None, ["self"]),
        ]:
            with self.subTest(grants=grants):
                google = Google({"F": grants}, **GMAIL)
                self.assertEqual(read(google), expected)
                self.assertFalse([url for url in google.asked if url.startswith("https://admin.googleapis.com/")])

    def test_a_company_account_without_the_directory_counts_colleagues_as_outsiders(self):
        google = Google({"F": [user(ALICE, "owner"), domain("corp.com")]}, users=None)
        self.assertEqual(read(google), file("F"))
        self.assertEqual(needed(ask(google, "create_file", {"parentId": "F"})), "public")

    def test_viewers_do_not_count_for_what_they_do_not_see(self):
        grants = [user(ALICE, "owner"), link()]
        clean, open_suggestion = {"body": {"content": [{"textRun": {"content": "a"}}]}}, {
            "tabs": [{"body": [{"textRun": {"suggestedInsertionIds": ["s1"]}}]}]
        }
        for case, facts, documents, arguments, expected in [
            ("comments", {}, {}, {"includeComments": True}, COMPANY),
            ("a document without suggestions", doc(), {"F": clean}, {}, file("F")),
            ("a document with a suggestion", doc(), {"F": open_suggestion}, {}, COMPANY),
            ("a document that Google does not check", doc(), {}, {}, COMPANY),
            ("copying is turned off", {"copyRequiresWriterPermission": True}, {}, {}, COMPANY),
        ]:
            with self.subTest(case):
                # The link lets in viewers only; the company's domain may comment.
                google = Google({"F": [*grants, domain("corp.com", "commenter")]}, facts={"F": facts}, documents=documents)
                hidden = "copyRequiresWriterPermission" in facts
                self.assertEqual(read(google, **arguments), ["self"] if hidden else expected)

    def test_an_export_can_hold_comments_that_viewers_do_not_see(self):
        grants = [user(ALICE, "owner"), link()]
        sheet = {"mimeType": "application/vnd.google-apps.spreadsheet"}
        clean = {"body": {"content": [{"textRun": {"content": "a"}}]}}
        for facts in (doc(), sheet):
            google = Google({"F": grants}, facts={"F": facts}, documents={"F": clean})
            for kind in ({}, *({"exportMimeType": name} for name in ("", "text/plain", "text/html", "application/pdf"))):
                with self.subTest(facts=facts, kind=kind):
                    self.assertEqual(read(google, tool="download_file_content", **kind), ["self"])
        # A commenter sees them too.
        google = Google({"F": [user(ALICE, "owner"), domain("corp.com", "commenter")]}, facts={"F": doc()})
        self.assertEqual(read(google, tool="download_file_content"), COMPANY)

    def test_a_download_of_an_uploaded_file_counts_the_viewers(self):
        google = Google({"F": [user(ALICE, "owner"), link()]})
        self.assertEqual(read(google, tool="download_file_content"), file("F"))
        self.assertEqual(read(google, tool="download_file_content", exportMimeType="text/plain"), ["self"])
        self.assertEqual(read(google, tool="download_file_content", revisionId="3"), ["self"])

    def test_everything_else_stays_with_the_person(self):
        google = Google({"F": [user(ALICE), link(allowFileDiscovery=True)]}, facts={"S": {"mimeType": "application/vnd.google-apps.shortcut"}})
        google.files["S"] = google.files["F"]
        self.assertEqual(read(google, "S"), ["self"])
        # An argument that this script does not know may add something to the result.
        self.assertEqual(read(google, includeHistory=True), ["self"])
        for tool in ["get_file_metadata", "get_file_permissions", "list_recent_files", "list_shared_drives"]:
            self.assertEqual(ask(google, tool, {})["delta"], {"audience": ["self"]})
        self.assertEqual(ask(google, "search_files", {"query": "x"})["delta"], {"audience": ["self"]})

    def test_an_outage_is_no_answer(self):
        class Down(Google):
            def __call__(self, url, **params):
                if url.endswith("/permissions"):
                    raise GoogleError("503")
                return super().__call__(url, **params)

        with self.assertRaises(GoogleError):
            read(Down({"F": []}))


class WriteTests(unittest.TestCase):
    def test_a_target_needs_data_that_its_readers_may_see(self):
        me = user(ALICE, "owner")
        crew = {"team@corp.com": [{"type": "USER", "email": "bob@corp.com"}, {"type": "GROUP", "email": "in@corp.com"}],
                "in@corp.com": [{"type": "USER", "email": "carol@corp.com"}, {"type": "GROUP", "email": "team@corp.com"}],
                "mixed@corp.com": [{"type": "USER", "email": "guest@partner.com"}],
                "all@corp.com": [{"type": "CUSTOMER"}]}
        for grants, expected in [
            ([me], ["self"]),
            ([me, user("Bob@corp.com")], COMPANY),
            ([me, domain("corp.com")], COMPANY),
            ([me, group("team@corp.com")], COMPANY),
            ([me, group("mixed@corp.com")], "public"),
            ([me, group("all@corp.com")], "public"),
            ([me, user("guest@partner.com")], "public"),
            ([me, user("left@corp.com")], "public"),
            ([me, domain("partner.com")], "public"),
            ([me, link()], "public"),
            ([me, link(view="published")], "public"),
            ([me, link(deleted=True)], ["self"]),
            (None, "public"),
        ]:
            with self.subTest(grants=grants):
                users = {ALICE: {}, "bob@corp.com": {}, "carol@corp.com": {}, "left@corp.com": {"suspended": True}}
                answer = ask(Google({"F": grants}, users=users, groups=crew), "create_file", {"parentId": "F"}, "new files: private")
                self.assertEqual(needed(answer), expected)
                # Nobody but the person is reached through their own files.
                self.assertEqual("trust" in answer["requires"], expected != ["self"])
                self.assertEqual(answer["emits"], ["google-workspace.changed"])
                self.assertNotIn("forwards", answer)

    def test_a_company_can_open_new_files_to_everyone_in_it(self):
        # Google keeps a new file private to its owner, unless the company's administrator changed that.
        self.assertEqual(needed(ask(Google({}), "create_file", {})), ["self"])
        self.assertEqual(needed(ask(Google({}), "create_file", {}, "new files: private")), ["self"])
        self.assertEqual(needed(ask(Google({}), "create_file", {}, "new files: company")), COMPANY)
        self.assertEqual(needed(ask(Google({}, users=None), "create_file", {}, "new files: company")), "public")
        self.assertEqual(needed(ask(Google({}, **GMAIL), "create_file", {}, "new files: company")), ["self"])

    def test_a_change_to_a_file_needs_its_own_readers(self):
        me = user(ALICE, "owner")
        for grants, expected in [([me], ["self"]), ([me, user("guest@partner.com")], file("F")), ([me, link()], file("F")), (None, "public")]:
            for tool in ["update_file", "upload_file_revision"]:
                with self.subTest(tool=tool, grants=grants):
                    self.assertEqual(needed(ask(Google({"F": grants}), tool, {"fileId": "F"})), expected)

    def test_the_answer_to_a_write_is_for_the_readers_of_the_file(self):
        me, guest = user(ALICE, "owner"), user("guest@partner.com")
        for grants, copied, changed in [([me], ["self"], ["self"]), ([me, guest], ["self"], file("F")), ([me, domain("corp.com")], COMPANY, COMPANY)]:
            with self.subTest(grants=grants):
                google = Google({"F": grants})
                self.assertEqual(ask(google, "copy_file", {"fileId": "F"})["delta"], {"audience": copied})
                for tool in ["update_file", "upload_file_revision"]:
                    self.assertEqual(ask(google, tool, {"fileId": "F"})["delta"], {"audience": changed})
        # A new file holds only what the session wrote.
        self.assertEqual(ask(Google({}), "create_file", {})["delta"], {})

    def test_an_empty_sharing_list_does_not_make_a_file_private(self):
        self.assertEqual(needed(ask(Google({"F": []}), "update_file", {"fileId": "F"})), "public")

    def test_a_copy_and_a_move_forward_who_reads_the_source(self):
        me = user(ALICE, "owner")
        for tool in ["copy_file", "update_file"]:
            for source, forwarded in [
                ([me], ["self"]),
                ([me, user("guest@partner.com")], ["self"]),
                ([me, domain("corp.com")], COMPANY),
                ([me, link(allowFileDiscovery=True)], "public"),
                ([me, link(view="published")], ["self"]),
                (None, ["self"]),
            ]:
                with self.subTest(tool=tool, source=source):
                    google = Google({"S": source, "F": [me, domain("corp.com")]})
                    answer = ask(google, tool, {"fileId": "S", "parentId": "F"})
                    self.assertEqual(answer["forwards"], {"audience": forwarded})
                    if tool == "copy_file":
                        self.assertEqual(needed(answer), COMPANY)

    def test_a_copy_without_a_folder_lands_beside_the_original(self):
        files = {"S": [user("ann@gmail.com")], "P": [user("ann@gmail.com"), link()]}
        beside = Google(files, facts={"S": {"parents": ["P"]}}, **GMAIL)
        self.assertEqual(needed(ask(beside, "copy_file", {"fileId": "S"})), "public")
        closed = {"S": {"parents": ["P"]}, "P": {"capabilities": {"canAddChildren": False}}}
        self.assertEqual(needed(ask(Google(files, facts=closed, **GMAIL), "copy_file", {"fileId": "S"})), ["self"])

    def test_turning_inheritance_on_adds_the_parents_readers(self):
        files = {"D": [user(ALICE)], "P": [user(ALICE), link()]}
        arguments = {"fileId": "D", "inheritedPermissionsDisabled": False}
        for parents in (["P"], None, ["hidden"]):
            with self.subTest(parents=parents):
                answer = ask(Google(files, facts={"D": {"parents": parents}}), "update_file", arguments)
                self.assertEqual(needed(answer), "public")
                self.assertEqual(answer["forwards"], {"audience": ["self"]})
        answer = ask(Google(files), "update_file", {**arguments, "inheritedPermissionsDisabled": True})
        self.assertEqual(needed(answer), ["self"])

    def test_letting_writers_share_needs_public_data(self):
        google = Google({"D": [user(ALICE)]})
        self.assertEqual(needed(ask(google, "update_file", {"fileId": "D", "writersCanShare": True})), "public")
        self.assertEqual(needed(ask(google, "update_file", {"fileId": "D", "writersCanShare": False})), ["self"])

    def test_an_argument_that_the_script_does_not_know_refuses_the_call(self):
        for tool, arguments in [
            ("create_file", {"parentId": "root", "parent_id": "F"}),
            ("copy_file", {"fileId": "F", "file_id": "S"}),
            ("update_file", {"fileId": "F", "downloadRestriction": {}}),
            ("update_file", {"fileId": "F", "inheritedPermissionsDisabled": "false"}),
            ("update_file", {}),
        ]:
            with self.subTest(tool=tool, arguments=arguments), self.assertRaises(ValueError):
                ask(Google({"F": [user(ALICE)]}), tool, arguments)


class EditorTests(unittest.TestCase):
    """Google's Docs, Sheets and Slides servers name a file by its Drive ID."""

    CALLS = [
        ("read_doc", "update_doc", "documentId", {"requests": []}),
        ("get_values", "update_values", "spreadsheetId", {"range": "A1", "values": [["x"]]}),
        ("read_presentation", "update_presentation", "presentationId", {"requests": []}),
    ]

    def test_a_read_and_a_change_follow_the_readers_of_the_file(self):
        me = user(ALICE, "owner")
        for grants, read_as, needs in [
            ([me], ["self"], ["self"]),
            ([me, domain("corp.com")], COMPANY, COMPANY),
            ([me, user("guest@partner.com")], file("F"), file("F")),
            (None, ["self"], "public"),
        ]:
            for reads, changes, name, content in self.CALLS:
                with self.subTest(tool=changes, grants=grants):
                    google = Google({"F": grants})
                    self.assertEqual(ask(google, reads, {name: "F"})["delta"]["audience"], read_as)
                    answer = ask(google, changes, {name: "F", **content})
                    self.assertEqual(needed(answer), needs)
                    self.assertEqual("trust" in answer["requires"], needs != ["self"])
                    self.assertEqual(answer["delta"], {"audience": read_as})

    def test_viewers_do_not_count_for_comments_and_suggestions(self):
        suggested = {"body": [{"textRun": {"suggestedInsertionIds": ["s1"]}}]}
        google = Google({"F": [user(ALICE, "owner"), link()]}, facts={"F": doc()}, documents={"F": suggested})
        clean = {"suggestionsViewMode": "PREVIEW_WITHOUT_SUGGESTIONS"}
        for arguments, expected in [({}, ["self"]), (clean, file("F")), ({**clean, "commentsIncluded": True}, ["self"])]:
            with self.subTest(arguments=arguments):
                self.assertEqual(ask(google, "read_doc", {"documentId": "F", **arguments})["delta"]["audience"], expected)

    def test_a_copied_sheet_reaches_the_readers_of_the_other_spreadsheet(self):
        me = user(ALICE, "owner")
        google = Google({"S": [me], "T": [me, domain("corp.com")]})
        copied = {"spreadsheetId": "S", "sheetId": 0, "destinationSpreadsheetId": "T"}
        answer = ask(google, "copy_sheet_to_another_spreadsheet", copied)
        self.assertEqual((needed(answer), answer["forwards"]), (COMPANY, {"audience": ["self"]}))

    def test_a_label_applies_to_a_document(self):
        google = Google({"F": [user(ALICE)]}, labels={"F": [{"id": "secret"}]})
        for tool, arguments in [("read_doc", {}), ("update_doc", {"requests": []})]:
            answer = ask(google, tool, {"documentId": "F", **arguments}, "label secret: blocked")
            self.assertEqual(answer["requires"]["attention"], ["blocked"])

    def test_a_call_without_its_file_is_refused(self):
        with self.assertRaises(ValueError):
            ask(Google({"F": [user(ALICE)]}), "update_doc", {"fileId": "F"})


class LabelTests(unittest.TestCase):
    HINT = "label secret: self\nlabel level/high: blocked\nlabel level/mid: review\nlabel team: company"

    def test_the_strictest_label_applies(self):
        grants = [user(ALICE), link(allowFileDiscovery=True)]
        level = lambda choice: {"id": "level", "fields": {"f": {"selection": [choice]}}}  # noqa: E731
        for labels, audience, marks in [
            ([], "public", []),
            ([{"id": "team"}], COMPANY, []),
            ([{"id": "team"}, {"id": "secret"}], ["self"], []),
            ([level("mid")], ["self"], ["google-workspace-review"]),
            ([level("mid"), level("high")], ["self"], ["blocked"]),
            ([level("low")], "public", []),
        ]:
            with self.subTest(labels=labels):
                answer = ask(Google({"F": grants}, labels={"F": labels}), "read_file_content", {"fileId": "F"}, self.HINT)
                self.assertEqual((answer["delta"]["audience"], answer["requires"]["attention"]), (audience, marks))

    def test_labels_that_nobody_shows_count_as_all_of_them(self):
        for owner, marks in [("bob@corp.com", ["blocked"]), ("sam@partner.com", [])]:
            google = Google({"F": [user(ALICE)]}, facts={"F": {"owners": [{"emailAddress": owner}]}})
            answer = ask(google, "read_file_content", {"fileId": "F"}, self.HINT)
            self.assertEqual((answer["delta"]["audience"], answer["requires"]["attention"]), (["self"], marks))

    def test_a_shortcut_does_not_hide_the_labels_of_the_file_it_opens(self):
        shortcut = {"mimeType": "application/vnd.google-apps.shortcut", "capabilities": {"canReadLabels": True}}
        for hint, marks in [(self.HINT, ["blocked"]), ("label level/mid: review", ["google-workspace-review"]), ("label secret: self", [])]:
            for owner in [ALICE, "sam@partner.com"]:
                facts = {"S": {**shortcut, "owners": [{"emailAddress": owner}]}}
                google = Google({"S": [user(ALICE)]}, facts=facts, labels={"S": []})
                for tool in ["read_file_content", "get_file_metadata", "copy_file"]:
                    with self.subTest(hint=hint, owner=owner, tool=tool):
                        answer = ask(google, tool, {"fileId": "S"}, hint)
                        self.assertEqual((answer["delta"]["audience"], answer["requires"]["attention"]), (["self"], marks))

    def test_a_list_may_not_quote_labelled_files(self):
        google = Google({})
        self.assertEqual(ask(google, "search_files", {}, self.HINT)["requires"]["attention"], ["blocked"])
        self.assertEqual(ask(google, "search_files", {"excludeContentSnippets": True}, self.HINT)["requires"]["attention"], [])

    def test_a_call_that_names_a_file_in_another_way_is_refused(self):
        # The claude.ai connector also accepts `file_id`, which would dodge the label.
        blocked = [{"id": "level", "fields": {"f": {"selection": ["high"]}}}]
        google = Google({"F": [user(ALICE)], "OK": [user(ALICE)]}, labels={"F": blocked, "OK": []})
        for tool in ["read_file_content", "download_file_content", "get_file_metadata", "get_file_permissions", "list_file_revisions"]:
            for arguments in [{"file_id": "F"}, {"fileId": "OK", "file_id": "F"}, {}]:
                with self.subTest(tool=tool, arguments=arguments):
                    with self.assertRaises(ValueError):
                        ask(google, tool, arguments, self.HINT)
            self.assertEqual(ask(google, tool, {"fileId": "F"}, self.HINT)["requires"]["attention"], ["blocked"])
            self.assertEqual(ask(google, tool, {"fileId": "OK"}, self.HINT)["requires"]["attention"], [])
        rich = {"fileId": "OK", "includeRichMetadata": True, "includeExternalityState": True, "excludeContentSnippets": True, "snippetVerbosity": "x"}
        self.assertEqual(ask(google, "get_file_metadata", rich, self.HINT)["requires"]["attention"], [])
        # Without label rules such a read stays with the person.
        self.assertEqual(ask(google, "get_file_metadata", {"file_id": "F"})["delta"], {"audience": ["self"]})

    def test_a_list_cannot_ask_for_quotes_in_another_way(self):
        arguments = {"excludeContentSnippets": True, "exclude_content_snippets": False}
        for tool in ["search_files", "list_recent_files"]:
            self.assertEqual(ask(Google({}), tool, arguments, self.HINT)["requires"]["attention"], ["blocked"])

    def test_a_rule_that_is_not_understood_refuses_the_call(self):
        with self.assertRaises(ValueError):
            ask(Google({}), "search_files", {}, "lable secret: blocked")


class ManyPeopleTests(unittest.TestCase):
    """A host serves each member with their own sign-in."""

    def ask(self, google, principal, directory=None, tool="read_file_content"):
        environ = {SCRIPT_TOKEN: "personal", "APPA_PRINCIPAL": principal}
        connect = lambda token, _: directory if token == "company" else google  # noqa: E731
        if directory:
            environ["APPA_PROVIDER_GOOGLE_WORKSPACE_DIRECTORY"] = "company"
        return SCRIPT.respond(consult(tool, {"fileId": "F"}), environ, connect, True)

    def test_a_member_can_use_a_personal_account_with_another_address(self):
        google = Google({"F": [user("ann@gmail.com", "owner")]}, **GMAIL)
        self.assertEqual(self.ask(google, "ann@work.example")["delta"], {"audience": ["self"]})
        google.files["F"].append(link())
        self.assertEqual(self.ask(google, "ann@work.example")["delta"], {"audience": file("F")})

    def test_with_a_directory_only_the_members_own_account_serves(self):
        directory = Google({})
        mine = Google({"F": [user(ALICE), domain("corp.com")]}, users=None)
        self.assertEqual(self.ask(mine, ALICE, directory)["delta"], {"audience": COMPANY})
        for principal in ["bob@corp.com", "stranger@partner.com"]:
            self.assertEqual(self.ask(mine, principal, directory)["requires"]["attention"], ["blocked"])
        # A personal account belongs to no company, so it can have any address.
        google = Google({"F": [user("ann@gmail.com", "owner")]}, **GMAIL)
        self.assertEqual(self.ask(google, ALICE, directory)["delta"], {"audience": ["self"]})

    def test_a_personal_sign_in_never_reads_the_directory(self):
        google = Google({"F": [user(ALICE), domain("corp.com")]})
        self.assertEqual(self.ask(google, ALICE)["delta"], {"audience": file("F")})
        self.assertFalse([url for url in google.asked if url.startswith("https://admin.googleapis.com/")])

    def test_without_a_person_or_their_sign_in_nothing_is_checked(self):
        for environ in [{SCRIPT_TOKEN: "personal"}, {"APPA_PRINCIPAL": ALICE}]:
            with self.subTest(environ=environ), self.assertRaises(RuntimeError):
                SCRIPT.respond(consult("read_file_content", {"fileId": "F"}), environ, lambda *_: Google({}), True)


KEY = "checks@any-project.iam.gserviceaccount.com"
KEY_VAR = "APPA_PROVIDER_GOOGLE_WORKSPACE_DIRECTORY"


REFUSED = object()


class OneKeyTests(unittest.TestCase):
    """One service account checks everyone's files. `own` is Google as a person's
    own sign-in, which only says whose account it is."""

    def ask(self, tool, arguments, files, principal="ann@gmail.com", delegated=None, own=None, subject=None, facts=None, hint=None):
        """`delegated` is Google as the person, where the key may act as them."""
        key = json.dumps({"type": "service_account", "client_email": KEY, "private_key": "", **({"subject": subject} if subject else {})})
        self.signed_in = []

        def access_token(credential, scopes, who=None, timeout=None):
            if credential == "personal":
                if own is REFUSED:
                    raise SignInRefused("expired")
                return "own"
            self.signed_in.append(who)
            if who and not delegated:
                raise SignInRefused("may not act for this person")
            return who or "itself"

        itself = Google(files, me=KEY, hd=None, users=None, facts=facts or {})
        google = {"itself": itself, "own": own}
        connect = lambda token, _: google.get(token, delegated)  # noqa: E731
        environ = {KEY_VAR: key, "APPA_PRINCIPAL": principal, **({SCRIPT_TOKEN: "personal"} if own else {})}
        with unittest.mock.patch("connections.access_token", access_token):
            return SCRIPT.respond(consult(tool, arguments, hint), environ, connect, True)

    def test_a_key_of_any_project_checks_the_files_shared_with_it(self):
        me, key = user("ann@gmail.com", "owner"), user(KEY)
        for grants, read_as, needs in [
            ([me, key], ["self"], ["self"]),
            ([me, key, user("sam@partner.com")], file("F"), file("F")),
            ([me, key, link()], file("F"), file("F")),
            # Drive does not list the readers to a key that may only view.
            (None, ["self"], "public"),
            # The key's own file names nobody who would read it through the key.
            ([key], ["self"], "public"),
        ]:
            with self.subTest(grants=grants):
                self.assertEqual(self.ask("read_file_content", {"fileId": "F"}, {"F": grants})["delta"]["audience"], read_as)
                answer = self.ask("upload_file_revision", {"fileId": "F", "textContent": "x"}, {"F": grants})
                self.assertEqual(needed(answer), needs)
        self.assertEqual(self.signed_in, ["ann@gmail.com", None])

    def test_what_is_not_shared_with_the_key_reads_as_private_and_takes_no_private_write(self):
        self.assertEqual(self.ask("read_file_content", {"fileId": "F"}, {})["delta"]["audience"], ["self"])
        self.assertEqual(needed(self.ask("upload_file_revision", {"fileId": "F", "textContent": "x"}, {})), "public")
        self.assertEqual(needed(self.ask("create_file", {"title": "x", "parentId": "D"}, {})), "public")

    def test_a_copy_lands_where_the_person_and_not_the_key_can_add(self):
        me, key = user("ann@gmail.com", "owner"), user(KEY)
        shared = {"F": [me, key], "D": [me, key, link()]}
        for facts, needs in [
            # The key cannot add to the folder, and the person perhaps can.
            ({"F": {"parents": ["D"]}, "D": {"capabilities": {"canAddChildren": False}}}, "public"),
            # A folder that the key cannot see.
            ({}, "public"),
        ]:
            self.assertEqual(needed(self.ask("copy_file", {"fileId": "F"}, shared, facts=facts)), needs)
        # The Drive tools may use an account that several people share. It may be
        # unable to add to the person's folder, and the copy then lands in its own root.
        private = {**shared, "D": [me, key]}
        beside = {"F": {"parents": ["D"]}}
        self.assertEqual(needed(self.ask("copy_file", {"fileId": "F"}, private, facts=beside)), "public")
        self.assertEqual(needed(self.ask("copy_file", {"fileId": "F", "parentId": "D"}, private, facts=beside)), ["self"])

    def test_a_companys_key_acts_as_the_person_and_reads_the_directory(self):
        google = Google({"F": [user(ALICE), user("bob@corp.com")]})
        answer = self.ask("upload_file_revision", {"fileId": "F", "textContent": "x"}, {}, ALICE, google, subject="admin@corp.com")
        self.assertEqual(needed(answer), file("F"))
        self.assertEqual(self.signed_in, [ALICE, "admin@corp.com"])
        self.assertTrue([url for url in google.asked if url.startswith("https://admin.googleapis.com/")])

    def test_nobody_knows_whose_my_drive_a_new_file_lands_in(self):
        # The Drive tools may use an account that several people share.
        self.assertEqual(needed(self.ask("create_file", {"title": "x"}, {})), "public")
        google = Google({"F": [user(ALICE)]})
        private = "new files: private"
        for tool, arguments, needs in [("create_file", {"title": "x"}, COMPANY), ("copy_file", {"fileId": "F"}, "public")]:
            answer = self.ask(tool, arguments, {}, ALICE, google, subject="admin@corp.com", hint=private)
            self.assertEqual(needed(answer), needs)
        # A copy beside a private original can land in that account too.
        google = Google({"F": [user(ALICE)], "D": [user(ALICE)]}, facts={"F": {"parents": ["D"]}})
        copied = self.ask("copy_file", {"fileId": "F"}, {}, ALICE, google, subject="admin@corp.com", hint=private)
        self.assertEqual(needed(copied), COMPANY)
        folder = {"D": [user("ann@gmail.com", "owner"), user(KEY)]}
        self.assertEqual(needed(self.ask("create_file", {"title": "x", "parentId": "D"}, folder)), ["self"])

    def test_a_change_to_the_root_of_my_drive_needs_the_readers_of_a_new_file(self):
        google = Google({"root": [user(ALICE, "owner")]})
        answer = self.ask("update_file", {"fileId": "root", "title": "x"}, {}, ALICE, google, subject="admin@corp.com")
        self.assertEqual(needed(answer), COMPANY)
        self.assertEqual(needed(ask(Google({"root": [user(ALICE, "owner")]}), "update_file", {"fileId": "root", "title": "x"})), ["self"])

    def test_the_key_checks_the_files_and_a_sign_in_only_says_whose_account_it_is(self):
        mine = Google({}, users=None)
        google = Google({"F": [user(ALICE), user("bob@corp.com")], "D": [user(ALICE)]}, facts={"F": {"parents": ["D"]}})
        answer = self.ask("upload_file_revision", {"fileId": "F", "textContent": "x"}, {}, ALICE, google, mine, "admin@corp.com")
        self.assertEqual(needed(answer), file("F"))
        self.assertEqual(self.signed_in, [ALICE, "admin@corp.com"])
        # The sign-in is asked for its own address, and for no file.
        self.assertEqual(mine.asked, [USERINFO, f"{DRIVE}/about"])
        # It says whose My Drive the tools use, so a new file there can hold private data.
        private = "new files: private"
        for tool, arguments in [("create_file", {"title": "x"}), ("copy_file", {"fileId": "F"})]:
            answer = self.ask(tool, arguments, {}, ALICE, google, mine, "admin@corp.com", hint=private)
            self.assertEqual(needed(answer), ["self"])

    def test_a_sign_in_to_another_persons_company_account_is_blocked(self):
        bobs = Google({}, users=None, me="bob@corp.com")
        google = Google({"F": [user("bob@corp.com")]}, me="bob@corp.com")
        answer = self.ask("read_file_content", {"fileId": "F"}, {}, ALICE, google, bobs, "admin@corp.com")
        self.assertEqual(answer["requires"]["attention"], ["blocked"])
        self.assertEqual(self.signed_in, ["bob@corp.com", "admin@corp.com"])

    def test_it_is_blocked_also_where_the_key_may_only_read_the_directory(self):
        key = json.dumps({"type": "service_account", "client_email": KEY, "subject": "admin@corp.com"})
        itself = Google({"F": [user("bob@corp.com", "owner"), user(KEY)]}, me=KEY, hd=None, users=None)
        google = {"own": Google({}, users=None, me="bob@corp.com"), "itself": itself, "admin@corp.com": Google({})}

        def access_token(credential, scopes, who=None, timeout=None):
            if credential == "personal":
                return "own"
            if who and "drive.readonly" in str(scopes):
                raise SignInRefused("may not act for this person")
            return who or "itself"

        environ = {KEY_VAR: key, SCRIPT_TOKEN: "personal", "APPA_PRINCIPAL": ALICE}
        with unittest.mock.patch("connections.access_token", access_token):
            answer = SCRIPT.respond(consult("read_file_content", {"fileId": "F"}), environ, lambda token, _: google[token], True)
        self.assertEqual(answer["requires"]["attention"], ["blocked"])

    def test_a_service_account_key_in_place_of_a_sign_in_names_nobody(self):
        key = json.dumps({"type": "service_account", "client_email": KEY, "subject": ALICE})
        for delegated in [True, False]:
            asked = []

            def access_token(credential, scopes, who=None, timeout=None):
                asked.append(who)  # noqa: B023
                if who and not delegated:  # noqa: B023
                    raise SignInRefused("may not act for this person")
                return who or "itself"

            files = {"F": [user(ALICE, "owner"), user(KEY)]}
            google = {ALICE: Google(files), "itself": Google(files, me=KEY, hd=None, users=None)}
            for shared, environ in [(False, {}), (True, {"APPA_PRINCIPAL": ALICE})]:
                asked.clear()
                with self.subTest(delegated=delegated, shared=shared), unittest.mock.patch("connections.access_token", access_token):
                    environ = {SCRIPT_TOKEN: key, **environ}
                    connect = lambda token, _: google[token]  # noqa: E731, B023
                    answer = SCRIPT.respond(consult("upload_file_revision", {"fileId": "F", "textContent": "x"}), environ, connect, shared)
                    self.assertEqual(needed(answer), ["self"])
                    self.assertEqual(asked[0], ALICE)
                    self.assertEqual(Connections(environ, shared, connect).person().email, ALICE)

    def test_without_delegation_the_key_still_checks_and_the_sign_in_does_not(self):
        me, key = user("ann@gmail.com", "owner"), user(KEY)
        mine = Google({"F": [me], "G": [me, link()]}, **GMAIL)
        ask = lambda tool, arguments, files: self.ask(tool, arguments, files, "ann@work.example", own=mine)  # noqa: E731
        revision = {"fileId": "F", "textContent": "x"}
        self.assertEqual(needed(ask("upload_file_revision", revision, {})), "public")
        # The sign-in tells the key that both addresses are the same person.
        self.assertEqual(needed(ask("upload_file_revision", revision, {"F": [me, key]})), ["self"])
        self.assertEqual(self.signed_in, ["ann@gmail.com", None])
        self.assertEqual(set(mine.asked), {USERINFO, f"{DRIVE}/about"})

    def test_an_expired_sign_in_does_not_stop_the_key(self):
        google = Google({"F": [user(ALICE)]})
        for own in [None, REFUSED]:
            ask = lambda tool, arguments: self.ask(tool, arguments, {}, ALICE, google, own, "admin@corp.com", hint="new files: private")  # noqa: E731, B023
            self.assertEqual(ask("read_file_content", {"fileId": "F"})["delta"]["audience"], ["self"])
            self.assertEqual(self.signed_in[0], ALICE)
            # Nobody says any more whose My Drive a new file lands in.
            self.assertEqual(needed(ask("create_file", {"title": "x"})), COMPANY)

    def test_an_outage_of_the_sign_in_is_no_answer(self):
        class Down(Google):
            def __call__(self, url, **params):
                raise GoogleError("503")

        with self.assertRaises(GoogleError):
            self.ask("read_file_content", {"fileId": "F"}, {}, ALICE, Google({"F": [user(ALICE)]}), Down({}), "admin@corp.com")


class CheckTests(unittest.TestCase):
    def check(self, google, delegated=False, **environ):
        def access_token(credential, scopes, who=None, timeout=None):
            if who and credential.startswith("{") and not delegated:
                raise SignInRefused("may not act for this person")
            return "token"

        with unittest.mock.patch("connections.access_token", access_token):
            return check_shared(environ, lambda *_: google)["reason"]

    def test_the_readiness_check_names_what_is_missing(self):
        key = json.dumps({"type": "service_account", "client_email": KEY})
        person = {"APPA_PRINCIPAL": ALICE}
        for environ, me, reason in [
            ({}, ALICE, "missing_credential"),
            (person, ALICE, "missing_credential"),
            # A token for everyone cannot say who opens one person's files.
            ({**person, KEY_VAR: "ya29"}, ALICE, "missing_credential"),
            ({**person, SCRIPT_TOKEN: "ya29"}, ALICE, "verified"),
            ({**person, SCRIPT_TOKEN: "ya29"}, "bob@corp.com", "other_account"),
            ({**person, KEY_VAR: key}, KEY, "verified"),
            ({**person, KEY_VAR: key, SCRIPT_TOKEN: "ya29"}, ALICE, "verified"),
            ({**person, KEY_VAR: key, SCRIPT_TOKEN: "ya29"}, "bob@corp.com", "other_account"),
            ({KEY_VAR: key}, KEY, "verified"),
        ]:
            with self.subTest(environ=environ, me=me):
                self.assertEqual(self.check(Google({}, me=me), **environ), reason)


class ScriptTests(unittest.TestCase):
    def run_script(self, request, script="drive-readers.py", **environ):
        with tempfile.TemporaryDirectory() as home:
            # No password store and no gcloud: nobody is signed in.
            environ = {"HOME": home, "PATH": home, "PYTHONDONTWRITEBYTECODE": "1", **environ}
            return subprocess.run([sys.executable, str(FOLDER / script)], input=json.dumps(request), capture_output=True, text=True, env=environ)

    def test_a_mandate_of_another_version_is_refused_before_the_credential_is_read(self):
        result = self.run_script(consult("create_file", {}, audiences=["self"]))
        self.assertEqual((result.returncode, result.stdout), (2, ""), result.stderr)

    def test_before_the_sign_in_reads_stay_private_and_writes_are_refused(self):
        result = self.run_script(consult("read_file_content", {"fileId": "F"}))
        self.assertEqual(json.loads(result.stdout)["answer"]["delta"], {"audience": ["self"]}, result.stderr)
        result = self.run_script(consult("create_file", {}))
        self.assertEqual((result.returncode, result.stdout), (1, ""))
        self.assertIn("sign_in.py", result.stderr)

    def test_a_shared_host_never_uses_the_computers_own_sign_in(self):
        with tempfile.TemporaryDirectory() as config:
            Path(config, "application_default_credentials.json").write_text('{"type": "authorized_user"}', encoding="utf-8")
            result = self.run_script(
                consult("read_file_content", {"fileId": "F"}), "drive-readers-multi-user.py", CLOUDSDK_CONFIG=config, APPA_PRINCIPAL=ALICE
            )
        self.assertEqual((result.returncode, result.stdout), (1, ""))
        self.assertIn("no Google login is set", result.stderr)


@unittest.skipUnless(tomllib, "needs Python 3.11")
class PolicyTests(unittest.TestCase):
    def test_both_targets_have_the_same_rules_for_googles_server(self):
        rules = []
        for target in ["single-user", "multi-user"]:
            policy = tomllib.loads((FOLDER / f"{target}.toml").read_text(encoding="utf-8"))["policy"]
            tools = [tool for tool in policy["tool"] if tool["name"].startswith("mcp/google-workspace/")]
            self.assertEqual(len(tools), 36)
            rules.append((policy["annotator"], tools, policy["sanitizer"]))
        self.assertEqual(rules[0], rules[1])


if __name__ == "__main__":
    os.environ.pop("CLOUDSDK_CONFIG", None)
    unittest.main()
