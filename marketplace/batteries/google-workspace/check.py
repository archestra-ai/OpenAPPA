"""Read-only connection check. It never prints a credential or anything that
Google answers."""

import json
import os

from connections import TOKEN_VAR, Connections
from drive_sharing import DRIVE
from google_client import TIMEOUT_VAR, Forbidden, GoogleError, MissingCredential, SignInRefused, rest_api
from workspace_directory import ROOT

SECONDS = 4


def status(state, reason, authentication="token"):
    return {"status": state, "authentication": authentication, "reason": reason}


def verified(look, authentication="token"):
    """What Google says to one read-only request."""
    try:
        reason = look()
    except SignInRefused:
        return status("needs_configuration", "invalid_credential", authentication)
    except MissingCredential:
        return status("needs_configuration", "missing_credential", authentication)
    except Forbidden:
        return status("needs_configuration", "insufficient_access", authentication)
    except GoogleError:
        return status("unavailable", "provider_unavailable", authentication)
    return status("needs_configuration", reason, authentication) if reason else status("ready", "verified", authentication)


def drive_answers(connections):
    """Whether Drive answers for the person, and for nobody else's account."""
    person = connections.person()
    if connections.asks_as:
        # The account itself says nothing about the person: only that it works.
        connections.person_call()(f"{DRIVE}/about", fields="user(emailAddress)")
    elif connections.shared and person.domain and person.drive_email != connections.principal.lower():
        # A company account names its holder. A personal one can have any address.
        return "other_account"
    return None


def check(environ=None, connect=rest_api):
    """One person's own sign-in."""
    environ = os.environ if environ is None else environ
    connections = Connections({TIMEOUT_VAR: SECONDS * 1000, **environ}, connect=connect)
    if not connections.credential:
        return status("needs_configuration", "missing_credential", "none")
    return verified(lambda: drive_answers(connections), "token" if environ.get(TOKEN_VAR) else "cli")


def check_shared(environ=None, connect=rest_api):
    """On a shared host: what checks one person's files, or without a person the
    key for everyone. A sign-in saved on that computer is nobody's here."""
    environ = os.environ if environ is None else environ
    connections = Connections({TIMEOUT_VAR: SECONDS * 1000, **environ}, shared=True, connect=connect)
    if not (connections.credential if connections.principal else connections.shared_key):
        return status("needs_configuration", "missing_credential", "none")

    def shared_key():
        call = connections.directory_call()
        if call:
            call(f"{ROOT}/users", customer="my_customer", maxResults=1)
        else:
            connections.key_call()(f"{DRIVE}/about", fields="user(emailAddress)")

    return verified((lambda: drive_answers(connections)) if connections.principal else shared_key)


if __name__ == "__main__":
    print(json.dumps(check()))
