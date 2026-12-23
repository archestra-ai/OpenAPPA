"""The connection check: is the key set, accepted, and allowed to list the members? For many
people: is it the key of the person who connects it, and is the shared key a service account's?

It prints one status object, and never a key, a name, or a response.
"""

import json
import sys

from consult import CannotAnswer
from ticket_readers import OtherAccount, api, directory


def status(state, reason, authentication="token"):
    return {"status": state, "authentication": authentication, "reason": reason}


def check():
    try:
        service = api()
        service.get("/api/me")
        directory(service).get("/api/members", page=1)
    except OtherAccount:
        return status("needs_configuration", "other_account")
    except CannotAnswer as error:
        if "is not set" in str(error):
            return status("needs_configuration", "missing_credential", "none")
        if "HTTP 401" in str(error):
            return status("needs_configuration", "invalid_credential")
        if "HTTP 403" in str(error):
            return status("needs_configuration", "insufficient_access")
        return status("unavailable", "provider_unavailable")
    return status("ready", "verified")


if __name__ == "__main__":
    json.dump(check(), sys.stdout)
