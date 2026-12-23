"""Read-only connection check for one person. It never prints a credential or
anything that Google answers."""

import json
import os

from connections import DRIVE_SCOPES, TOKEN_VAR
from drive_sharing import drive_address
from google_client import Forbidden, GoogleError, SignInRefused, access_token, rest_api
from saved_sign_in import local_sign_in


def check(environ=None, connect=rest_api, signed_in=local_sign_in):
    environ = os.environ if environ is None else environ
    token = (environ.get(TOKEN_VAR) or "").strip()
    authentication = "token" if token else "cli"

    def result(status, reason):
        return {"status": status, "authentication": authentication, "reason": reason}

    credential = token or signed_in(environ)
    if not credential:
        return {"status": "needs_configuration", "authentication": "none", "reason": "missing_credential"}
    try:
        drive_address(connect(access_token(credential, DRIVE_SCOPES, timeout=4), 4))
    except SignInRefused:
        return result("needs_configuration", "invalid_credential")
    except Forbidden:
        return result("needs_configuration", "insufficient_access")
    except GoogleError:
        return result("unavailable", "provider_unavailable")
    return result("ready", "verified")


if __name__ == "__main__":
    print(json.dumps(check()))
