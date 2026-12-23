"""Sign in to Google once, for the battery's checks on this computer.

    python3 sign_in.py client.json            personal and company accounts
    python3 sign_in.py client.json --company  also read the company's Directory
    python3 sign_in.py --forget               remove the saved sign-in

`client.json` is an OAuth client of the type "Desktop app" from your own Google
Cloud project. The browser opens Google's page, and Google sends the answer back
to this computer. The sign-in is read-only and stays in the system's password
store. Use the same Google account as your Drive tools.
"""

import base64
import hashlib
import http.server
import json
import secrets
import sys
import urllib.parse
import urllib.request
import webbrowser

import saved_sign_in
from drive_sharing import signed_in_person
from google_client import OPENER, TOKEN_URL, GoogleError, access_token, rest_api
from workspace_directory import SCOPES as DIRECTORY_SCOPES

AUTHORIZE = "https://accounts.google.com/o/oauth2/v2/auth"
SCOPES = ["openid", "email", "https://www.googleapis.com/auth/drive.readonly"]
WAIT_SECONDS = 300


def client_of(path):
    with open(path, encoding="utf-8") as file:
        client = json.load(file)
    if "installed" not in client:
        raise GoogleError('this is not an OAuth client of the type "Desktop app"')
    return client["installed"]["client_id"], client["installed"]["client_secret"]


class Answer(http.server.BaseHTTPRequestHandler):
    """Google sends the browser back here once."""

    def do_GET(self):
        query = urllib.parse.parse_qs(urllib.parse.urlparse(self.path).query)
        if query.get("state") == [self.server.state] and ("code" in query or "error" in query):
            self.server.answer = query
            text = "Signed in. You can close this tab." if "code" in query else "Google did not sign you in."
            self.send_response(200)
        else:
            text = "Nothing to see here."
            self.send_response(404)
        self.send_header("Content-Type", "text/plain; charset=utf-8")
        self.end_headers()
        self.wfile.write(text.encode())

    def log_message(self, *_):
        """The address holds the sign-in's code, so nothing is logged."""


def ask_google(client_id, client_secret, scopes, open_browser=webbrowser.open, open_url=OPENER.open):
    """The refresh token of whoever signs in."""
    verifier = secrets.token_urlsafe(64)
    challenge = base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).rstrip(b"=").decode()
    with http.server.HTTPServer(("127.0.0.1", 0), Answer) as server:
        server.state, server.answer, server.timeout = secrets.token_urlsafe(32), None, WAIT_SECONDS
        redirect = f"http://127.0.0.1:{server.server_port}"
        address = f"{AUTHORIZE}?" + urllib.parse.urlencode(
            {
                "client_id": client_id,
                "redirect_uri": redirect,
                "response_type": "code",
                "scope": " ".join(scopes),
                "state": server.state,
                "code_challenge": challenge,
                "code_challenge_method": "S256",
                "access_type": "offline",
                "prompt": "consent select_account",
            }
        )
        print(f"Sign in with Google in your browser. If it does not open, go to:\n\n{address}\n")
        open_browser(address)
        for _ in range(20):
            server.handle_request()
            if server.answer:
                break
        answer = server.answer
    if not answer:
        raise GoogleError("no sign-in arrived from the browser")
    if "error" in answer:
        raise GoogleError(f"Google did not sign you in: {answer['error'][0]}")
    grant = {
        "grant_type": "authorization_code",
        "code": answer["code"][0],
        "client_id": client_id,
        "client_secret": client_secret,
        "redirect_uri": redirect,
        "code_verifier": verifier,
    }
    request = urllib.request.Request(TOKEN_URL, data=urllib.parse.urlencode(grant).encode())
    try:
        with open_url(request, timeout=30) as response:
            granted = json.load(response)
    except (OSError, ValueError) as error:
        raise GoogleError(f"Google did not accept the sign-in: {error}") from error
    missing = set(scopes) - {"openid", "email"} - set(granted.get("scope", "").split())
    if missing:
        raise GoogleError("Google's page has a box for each permission. Sign in again and tick them all")
    if not granted.get("refresh_token"):
        raise GoogleError("Google issued no lasting sign-in")
    return granted["refresh_token"]


def main(arguments):
    if arguments == ["--forget"]:
        print("Removed." if saved_sign_in.forget() else "No sign-in was saved.")
        return
    paths = [argument for argument in arguments if argument != "--company"]
    if len(paths) != 1 or paths[0].startswith("-"):
        print(__doc__)
        raise SystemExit(2)
    client_id, client_secret = client_of(paths[0])
    refresh_token = ask_google(client_id, client_secret, SCOPES + (DIRECTORY_SCOPES if "--company" in arguments else []))
    sign_in = json.dumps(
        {
            "type": "authorized_user",
            "client_id": client_id,
            "client_secret": client_secret,
            "refresh_token": refresh_token,
        }
    )
    person = signed_in_person(rest_api(access_token(sign_in, SCOPES)))
    saved_sign_in.save(sign_in)
    print(f"Signed in as {person.drive_email}. The battery can check your Google Drive files now.")


if __name__ == "__main__":
    try:
        main(sys.argv[1:])
    except (RuntimeError, OSError, ValueError, KeyError) as error:
        print(f"Not signed in: {error}", file=sys.stderr)
        raise SystemExit(1)
