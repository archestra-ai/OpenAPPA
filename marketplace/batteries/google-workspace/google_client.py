"""How the battery's scripts sign in to Google and read its APIs.

A credential is one of these, and the scripts tell them apart:

  an access token         as `ya29...`; it expires after about an hour
  a person's sign-in      the JSON that `sign_in.py` or
                          `gcloud auth application-default login` writes, with
                          a refresh token. Works for any Google account.
  a service account key   from any Google Cloud project. With domain-wide
                          delegation it acts as the people of one company.
                          Without it, it acts as itself: it sees the files that
                          someone shared with its own address.

Only Google's own addresses get a credential, whatever a key file says.
"""

import base64
import hashlib
import json
import time
import urllib.error
import urllib.parse
import urllib.request
from concurrent.futures import ThreadPoolExecutor

TOKEN_URL = "https://oauth2.googleapis.com/token"
TIMEOUT_SECONDS = 30
# The time the runtime gives one check, where the host says it.
TIMEOUT_VAR = "APPA_CONSULT_TIMEOUT_MS"
# Requests in flight for one check.
WORKERS = 12


class GoogleError(RuntimeError):
    """Google did not answer, so nothing is known."""


class NotFound(GoogleError):
    """404: the path names nothing that the credential can see."""


class Forbidden(GoogleError):
    """403: the credential may not read what the path names."""


class SignInRefused(GoogleError):
    """The sign-in expired, was revoked, or may not act for this person."""


# Google says that the credential cannot see what it asked for.
CLOSED = (NotFound, Forbidden)


class MissingCredential(RuntimeError):
    """Nobody signed in."""


class NoRedirect(urllib.request.HTTPRedirectHandler):
    """A redirect would send the credential to another address."""

    def redirect_request(self, *_):
        return None


OPENER = urllib.request.build_opener(NoRedirect)


def timeout_seconds(environ):
    try:
        return min(TIMEOUT_SECONDS, max(0.5, int(environ[TIMEOUT_VAR]) / 1000))
    except (KeyError, ValueError):
        return TIMEOUT_SECONDS


def quota_spent(body):
    """Google also answers 403 for a used-up quota, which says nothing about access."""
    try:
        reasons = [error.get("reason", "") for error in json.loads(body)["error"]["errors"]]
    except (ValueError, KeyError, TypeError, AttributeError):
        return False
    return any(reason.lower().endswith(("quotaexceeded", "limitexceeded")) for reason in reasons)


def rest_api(token, timeout=TIMEOUT_SECONDS, open_url=OPENER.open):
    """A reader of Google's APIs: `call(url, **query)` returns the JSON answer."""

    def call(url, **params):
        query = f"?{urllib.parse.urlencode(params)}" if params else ""
        request = urllib.request.Request(f"{url}{query}", headers={"Authorization": f"Bearer {token}"})
        try:
            with open_url(request, timeout=timeout) as response:
                return json.load(response)
        except urllib.error.HTTPError as error:
            if error.code == 404:
                raise NotFound(f"GET {url} failed: 404") from error
            if error.code == 403 and not quota_spent(error.read()):
                raise Forbidden(f"GET {url} failed: 403") from error
            if error.code == 401:
                raise SignInRefused("Google refused the sign-in: it expired or was revoked. Sign in again") from error
            raise GoogleError(f"GET {url} failed: {error.code}") from error
        except (OSError, ValueError) as error:
            raise GoogleError(f"GET {url} failed: {type(error).__name__}") from error

    return call


def paginated(call, url, key, **params):
    seen = set()
    token = None
    while True:
        page = call(url, **params, **({"pageToken": token} if token else {}))
        yield from page.get(key, [])
        token = page.get("nextPageToken")
        if not token:
            return
        if token in seen:
            raise GoogleError("Google repeated a page")
        seen.add(token)


def quote(segment):
    return urllib.parse.quote(segment, safe="")


def each(look, keys):
    """`look` for every key, some at a time. One failure fails them all."""
    keys = list(keys)
    if len(keys) < 2:
        return [look(key) for key in keys]
    with ThreadPoolExecutor(WORKERS) as pool:
        return list(pool.map(look, keys))


# --- credentials ---


def service_account(credential):
    """The key's fields, or None for another kind of credential."""
    try:
        key = json.loads(credential or "")
    except ValueError:
        return None
    return key if isinstance(key, dict) and key.get("type") == "service_account" else None


def access_token(credential, scopes, principal=None, timeout=TIMEOUT_SECONDS, open_url=OPENER.open):
    """An access token for one credential. A service account acts as `principal`,
    or as itself without one."""
    credential = credential.strip()
    if not credential.startswith("{"):
        return credential
    try:
        key = json.loads(credential)
    except ValueError as error:
        raise GoogleError("the Google credential is not valid JSON") from error
    if key.get("type") == "service_account":
        return exchange(service_account_grant(key, scopes, principal), timeout, open_url)
    if key.get("type") == "authorized_user":
        grant = {"grant_type": "refresh_token"}
        for name in ("client_id", "client_secret", "refresh_token"):
            if not isinstance(key.get(name), str):
                raise GoogleError(f"the Google sign-in has no {name}")
            grant[name] = key[name]
        return exchange(grant, timeout, open_url)
    raise GoogleError(
        "the Google credential is neither a person's sign-in nor a service account key. "
        "An OAuth client's JSON alone signs nobody in: run sign_in.py with it"
    )


def exchange(grant, timeout, open_url):
    request = urllib.request.Request(TOKEN_URL, data=urllib.parse.urlencode(grant).encode())
    try:
        with open_url(request, timeout=timeout) as response:
            token = json.load(response).get("access_token")
    except urllib.error.HTTPError as error:
        try:
            reason = json.loads(error.read()).get("error")
        except (ValueError, AttributeError):
            reason = None
        if reason == "invalid_grant":
            raise SignInRefused("the Google sign-in expired or was revoked. Sign in again") from error
        if reason in ("unauthorized_client", "access_denied"):
            raise SignInRefused("the service account may not act for this person: check its domain-wide delegation") from error
        raise GoogleError(f"Google issued no access token: {error.code}") from error
    except (OSError, ValueError) as error:
        raise GoogleError(f"Google issued no access token: {type(error).__name__}") from error
    if not token:
        raise GoogleError("Google issued no access token")
    return token


def service_account_grant(key, scopes, principal):
    now = int(time.time())
    claims = {
        "iss": key["client_email"],
        **({"sub": principal} if principal else {}),
        "scope": " ".join(scopes),
        "aud": TOKEN_URL,
        "iat": now,
        "exp": now + 600,
    }
    return {
        "grant_type": "urn:ietf:params:oauth:grant-type:jwt-bearer",
        "assertion": signed_jwt(claims, key["private_key"]),
    }


def base64url(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def signed_jwt(claims, pem):
    """RS256, with nothing but the standard library to install."""
    head = base64url(json.dumps({"alg": "RS256", "typ": "JWT"}).encode())
    body = f"{head}.{base64url(json.dumps(claims).encode())}"
    modulus, exponent = rsa_key(pem)
    size = (modulus.bit_length() + 7) // 8
    # PKCS #1 v1.5: the DigestInfo of a SHA-256 hash.
    digest = bytes.fromhex("3031300d060960864801650304020105000420") + hashlib.sha256(body.encode()).digest()
    block = b"\x00\x01" + b"\xff" * (size - len(digest) - 3) + b"\x00" + digest
    signature = pow(int.from_bytes(block, "big"), exponent, modulus)
    return f"{body}.{base64url(signature.to_bytes(size, 'big'))}"


def rsa_key(pem):
    """The modulus and private exponent of a PKCS #8 key, as Google writes them."""
    lines = [line for line in pem.strip().splitlines() if not line.startswith("-----")]
    try:
        _version, _algorithm, wrapped = der_items(der_items(base64.b64decode("".join(lines)))[0])[:3]
        numbers = der_items(der_items(wrapped)[0])
        return int.from_bytes(numbers[1], "big"), int.from_bytes(numbers[3], "big")
    except (ValueError, IndexError) as error:
        raise GoogleError("the service account's private key cannot be read") from error


def der_items(data):
    """The contents of each DER element in `data`."""
    items = []
    at = 0
    while at < len(data):
        length = data[at + 1]
        at += 2
        if length & 0x80:
            count = length & 0x7F
            length = int.from_bytes(data[at : at + count], "big")
            at += count
        if at + length > len(data):
            raise ValueError("truncated")
        items.append(data[at : at + length])
        at += length
    return items
