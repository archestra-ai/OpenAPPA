"""Read-only connection check. It never prints a credential or anything that
Google answers."""

import json
import os

from connections import DIRECTORY_VAR, DRIVE_SCOPES, PRINCIPAL_VAR, TOKEN_VAR
from drive_sharing import signed_in_person
from google_client import Forbidden, GoogleError, SignInRefused, access_token, rest_api
from saved_sign_in import local_sign_in
from workspace_directory import ROOT
from workspace_directory import SCOPES as DIRECTORY_SCOPES

SECONDS = 4


def status(state, reason, authentication="token"):
    return {"status": state, "authentication": authentication, "reason": reason}


def verified(look, authentication="token"):
    """What Google says to one read-only request."""
    try:
        reason = look()
    except SignInRefused:
        return status("needs_configuration", "invalid_credential", authentication)
    except Forbidden:
        return status("needs_configuration", "insufficient_access", authentication)
    except GoogleError:
        return status("unavailable", "provider_unavailable", authentication)
    return status("needs_configuration", reason, authentication) if reason else status("ready", "verified", authentication)


def check(environ=None, connect=rest_api, signed_in=local_sign_in):
    """One person's own sign-in."""
    environ = os.environ if environ is None else environ
    token = (environ.get(TOKEN_VAR) or "").strip()
    credential = token or signed_in(environ)
    if not credential:
        return status("needs_configuration", "missing_credential", "none")

    def drive():
        signed_in_person(connect(access_token(credential, DRIVE_SCOPES, timeout=SECONDS), SECONDS))

    return verified(drive, "token" if token else "cli")


def check_shared(environ=None, connect=rest_api):
    """On a shared host: a person's sign-in, or without one the company's key.
    A sign-in saved on that computer is nobody's here."""
    environ = os.environ if environ is None else environ
    principal = environ.get(PRINCIPAL_VAR)
    credential = environ.get(TOKEN_VAR if principal else DIRECTORY_VAR)
    if not credential:
        return status("needs_configuration", "missing_credential", "none")

    def drive():
        person = signed_in_person(connect(access_token(credential, DRIVE_SCOPES, principal, SECONDS), SECONDS), principal)
        # A company account names its holder. A personal one can have any address.
        if person.domain and person.drive_email.lower() != principal.lower():
            return "other_account"
        return None

    def directory():
        call = connect(access_token(credential, DIRECTORY_SCOPES, timeout=SECONDS), SECONDS)
        call(f"{ROOT}/users", customer="my_customer", maxResults=1)

    return verified(drive if principal else directory)


if __name__ == "__main__":
    print(json.dumps(check()))
