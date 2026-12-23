import base64
import contextlib
import http.client
import io
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
import unittest
import unittest.mock
import urllib.error
import urllib.parse

FOLDER = Path(__file__).resolve().parent
sys.path.insert(0, str(FOLDER))
import google_client as client  # noqa: E402
import saved_sign_in  # noqa: E402
import sign_in  # noqa: E402

PERSON = json.dumps({"type": "authorized_user", "client_id": "c", "client_secret": "fixture-secret", "refresh_token": "r"})


def answers(body):
    """An opener that keeps each request and answers it with `body`."""
    asked = []

    def open_url(request, timeout):
        asked.append((request.full_url, dict(urllib.parse.parse_qsl((request.data or b"").decode()))))
        return io.BytesIO(json.dumps(body).encode())

    return open_url, asked


def refuses(code, body):
    def open_url(request, timeout):
        raise urllib.error.HTTPError(request.full_url, code, "no", {}, io.BytesIO(json.dumps(body).encode()))

    return open_url


class CredentialTests(unittest.TestCase):
    def test_a_token_is_used_as_it_is(self):
        self.assertEqual(client.access_token(" ya29.x\n", []), "ya29.x")

    def test_a_persons_sign_in_is_refreshed_at_googles_own_address(self):
        open_url, asked = answers({"access_token": "fresh"})
        # Whatever address a key names, it gets no secret.
        moved = json.dumps({**json.loads(PERSON), "token_uri": "https://evil.example"})
        self.assertEqual(client.access_token(moved, [], open_url=open_url), "fresh")
        self.assertEqual(asked[0][0], client.TOKEN_URL)
        self.assertEqual(asked[0][1]["refresh_token"], "r")

    def test_a_refused_sign_in_says_what_to_do_and_no_secret(self):
        for reason in ["invalid_grant", "unauthorized_client"]:
            with self.assertRaises(client.SignInRefused) as caught:
                client.access_token(PERSON, [], open_url=refuses(400, {"error": reason}))
            self.assertNotIn("fixture-secret", str(caught.exception))

    def test_anything_else_is_no_credential(self):
        for text in ["{", '{"installed": {}}', '{"type": "authorized_user"}']:
            with self.subTest(text=text), self.assertRaises(client.GoogleError):
                client.access_token(text, [], open_url=lambda *_, **__: self.fail("asked Google"))

    @unittest.skipUnless(shutil.which("openssl"), "needs openssl")
    def test_a_service_account_signs_for_the_person_it_acts_as(self):
        with tempfile.TemporaryDirectory() as folder:
            key, public, body, signature = (Path(folder, name) for name in ("key", "public", "body", "signature"))
            run = lambda *command: subprocess.run(["openssl", *map(str, command)], check=True, capture_output=True, text=True)  # noqa: E731
            run("genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048", "-out", key)
            run("pkey", "-in", key, "-pubout", "-out", public)
            account = {"type": "service_account", "client_email": "bot@project.example", "private_key": key.read_text()}
            open_url, asked = answers({"access_token": "acting"})
            token = client.access_token(json.dumps(account), ["scope"], "alice@corp.com", open_url=open_url)
            self.assertEqual(token, "acting")
            signed, _, sealed = asked[0][1]["assertion"].rpartition(".")
            decode = lambda text: base64.urlsafe_b64decode(text + "=" * (-len(text) % 4))  # noqa: E731
            self.assertEqual(json.loads(decode(signed.split(".")[1]))["sub"], "alice@corp.com")
            body.write_text(signed)
            signature.write_bytes(decode(sealed))
            self.assertIn("Verified OK", run("dgst", "-sha256", "-verify", public, "-signature", signature, body).stdout)
            # Without a person it acts as itself, also where its JSON names one.
            client.access_token(json.dumps({**account, "subject": "admin@corp.com"}), ["scope"], open_url=open_url)
            self.assertNotIn("sub", json.loads(decode(asked[1][1]["assertion"].split(".")[1])))


class ApiTests(unittest.TestCase):
    def test_each_refusal_says_whether_access_is_the_reason(self):
        spent = {"error": {"errors": [{"reason": "userRateLimitExceeded"}]}}
        for code, body, kind in [
            (404, {}, client.NotFound),
            (403, {}, client.Forbidden),
            (401, {}, client.SignInRefused),
            (403, spent, client.GoogleError),
            (503, {}, client.GoogleError),
        ]:
            with self.subTest(code=code, body=body), self.assertRaises(client.GoogleError) as caught:
                client.rest_api("ya29", open_url=refuses(code, body))("https://www.googleapis.com/x")
            self.assertIs(type(caught.exception), kind)

    def test_a_redirect_is_not_followed(self):
        self.assertIsNone(client.NoRedirect().redirect_request(None, None, 302, "", {}, "https://evil.example"))

    def test_a_repeated_page_is_an_error(self):
        with self.assertRaises(client.GoogleError):
            list(client.paginated(lambda url, **_: {"items": [1], "nextPageToken": "same"}, "u", "items"))


class StoreTests(unittest.TestCase):
    def test_the_sign_in_never_shows_in_a_command(self):
        kept = {}

        def run(command, input, **_):
            self.assertNotIn("fixture-secret", " ".join(command))
            if input:
                kept["value"] = input.split()[-1]
            return subprocess.CompletedProcess(command, 0 if kept else 1, kept.get("value", ""), "")

        for platform in ["darwin", "linux"]:
            kept.clear()
            with self.subTest(platform), unittest.mock.patch.object(sys, "platform", platform):
                self.assertIsNone(saved_sign_in.load({}, run))
                saved_sign_in.save(PERSON, {}, run)
                self.assertEqual(saved_sign_in.load({}, run), PERSON)

    def test_a_store_that_kept_nothing_is_an_error(self):
        def run(command, **_):
            return subprocess.CompletedProcess(command, 0, "", "")

        with unittest.mock.patch.object(sys, "platform", "darwin"), self.assertRaises(saved_sign_in.NoStore):
            saved_sign_in.save(PERSON, {}, run)


class SignInTests(unittest.TestCase):
    SCOPE = "https://www.googleapis.com/auth/drive.readonly"

    def sign_in(self, granted, **answer):
        """The browser's part: Google's page sends the answer back."""
        open_url, asked = answers(granted)
        replies = []

        def browser(address):
            query = dict(urllib.parse.parse_qsl(urllib.parse.urlparse(address).query))
            self.assertEqual(query["code_challenge_method"], "S256")

            def visit():
                port = urllib.parse.urlparse(query["redirect_uri"]).port
                for reply in [{"code": "stolen", "state": "guess"}, {"state": query["state"], **answer}]:
                    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=10)
                    connection.request("GET", f"/?{urllib.parse.urlencode(reply)}")
                    replies.append(connection.getresponse().status)
                    connection.close()

            thread = threading.Thread(target=visit)
            thread.start()
            self.addCleanup(thread.join)

        with contextlib.redirect_stdout(io.StringIO()) as printed:
            token = sign_in.ask_google("client", "fixture-secret", sign_in.SCOPES, browser, open_url)
        self.assertNotIn("fixture-secret", printed.getvalue())
        self.assertEqual(replies[0], 404)
        return token, asked

    def test_only_the_answer_to_this_sign_in_counts(self):
        token, asked = self.sign_in({"refresh_token": "lasting", "scope": self.SCOPE}, code="mine")
        self.assertEqual(token, "lasting")
        self.assertEqual(asked[0][1]["code"], "mine")
        self.assertTrue(asked[0][1]["code_verifier"])

    def test_a_box_left_empty_or_a_refusal_is_no_sign_in(self):
        with self.assertRaisesRegex(client.GoogleError, "tick every box"):
            self.sign_in({"refresh_token": "lasting", "scope": "openid"}, code="mine")
        with self.assertRaisesRegex(client.GoogleError, "access_denied"):
            self.sign_in({}, error="access_denied")

    def test_a_client_of_another_type_is_refused(self):
        with tempfile.NamedTemporaryFile("w", suffix=".json") as file:
            file.write('{"web": {"client_id": "c", "client_secret": "s"}}')
            file.flush()
            with self.assertRaisesRegex(client.GoogleError, "Desktop app"):
                sign_in.client_of(file.name)


if __name__ == "__main__":
    unittest.main()
