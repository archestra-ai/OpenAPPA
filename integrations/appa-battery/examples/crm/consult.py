"""What every script of this battery shares: read one request, answer once, or fail.

OpenAPPA runs a script once for each question. The request is one JSON object on standard
input, and the answer is one JSON object on standard output. A script that cannot answer
exits nonzero. OpenAPPA then has no answer and refuses the call, so a script never prints a
guess.
"""

import json
import os
import sys
import time
import urllib.error
import urllib.parse
import urllib.request

MAX_REQUEST_BYTES = 4 * 1024 * 1024
MAX_RESPONSE_BYTES = 8 * 1024 * 1024
# Kept from the time OpenAPPA gives one answer, so that the answer still arrives.
MARGIN_SECONDS = 0.5
STARTED = time.monotonic()


class CannotAnswer(Exception):
    """The reason goes to the operator's log: no key, name, or response body in it.

    A script that labels a call can also tell the agent what to do, with `retry`. Without it,
    the agent reads that the same call will not help until a person fixes something. "revise" to
    change the call, and `arguments` names what is wrong in it; "later" to try the same call
    again; "after_repair" when a person must fix something first."""

    def __init__(self, reason, retry=None, arguments=()):
        super().__init__(reason)
        self.refusal = {"retry": retry, **({"arguments": list(arguments)} if arguments else {})} if retry else None


class NotFound(CannotAnswer):
    """The service says that the record does not exist."""


def serve(kind, names, answer):
    """Answer one request of `kind` for one of `names` with what `answer(request)` returns."""
    try:
        request = json.loads(sys.stdin.buffer.read(MAX_REQUEST_BYTES))
        if not isinstance(request, dict) or request.get("version") != 1:
            raise CannotAnswer("the request is not a version 1 object")
        if request.get("kind") != kind or request.get("name") not in names:
            raise CannotAnswer(f"the request is not a {kind} request for {' or '.join(names)}")
        result = answer(request)
    except CannotAnswer as error:
        if kind != "annotation" or not error.refusal:
            sys.exit(f"{names[0]}: {error}")
        print(f"{names[0]}: {error}", file=sys.stderr)
        json.dump({"version": 1, "refusal": error.refusal}, sys.stdout)
        return
    except Exception as error:  # A bug or a response of another shape: name the kind only.
        sys.exit(f"{names[0]}: unexpected {type(error).__name__}")
    json.dump({"version": 1, "answer": result}, sys.stdout)


def segment(value, what):
    """A value from the call as one URL path segment, so it cannot name another path."""
    if not isinstance(value, str) or not value or value in (".", ".."):
        raise CannotAnswer(f"{what} must be a non-empty string")
    return urllib.parse.quote(value, safe="")


class NoRedirect(urllib.request.HTTPRedirectHandler):
    """Another address would get the key that this one was given."""

    def redirect_request(self, *_):
        return None


class Api:
    """GET requests to the service, with the address and key OpenAPPA hands this script."""

    def __init__(self, url_variable, token_variable):
        self.url = os.environ.get(url_variable, "").rstrip("/")
        self.token = os.environ.get(token_variable, "")
        for variable, value in ((url_variable, self.url), (token_variable, self.token)):
            if not value:
                raise CannotAnswer(f"{variable} is not set")
        self.opener = urllib.request.build_opener(NoRedirect)

    def get(self, path, **query):
        url = f"{self.url}{path}"
        if query:
            url = f"{url}?{urllib.parse.urlencode(query)}"
        try:
            request = urllib.request.Request(url, headers={"Authorization": f"Bearer {self.token}"})
            with self.opener.open(request, timeout=remaining_seconds()) as response:
                return json.loads(response.read(MAX_RESPONSE_BYTES))
        except urllib.error.HTTPError as error:
            if error.code == 404:
                raise NotFound("the service has no such record") from None
            later = "later" if error.code == 429 or error.code >= 500 else None
            raise CannotAnswer(f"the service answered HTTP {error.code}", retry=later) from None
        except OSError:
            raise CannotAnswer("the service did not answer in time", retry="later") from None
        except ValueError:
            raise CannotAnswer("the service did not answer with JSON") from None


def remaining_seconds():
    budget = float(os.environ.get("APPA_CONSULT_TIMEOUT_MS", "5000")) / 1000
    left = budget - MARGIN_SECONDS - (time.monotonic() - STARTED)
    if left <= 0:
        raise CannotAnswer("no time is left to ask the service", retry="later")
    return left
