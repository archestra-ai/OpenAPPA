"""The connection check: is the key set, accepted, and allowed to list the members?

It prints one status object, and never a key, a name, or a response.
"""

import json
import sys

from consult import CannotAnswer
from ticket_readers import api


def status(state, reason, authentication="token"):
    return {"status": state, "authentication": authentication, "reason": reason}


def check(service_account=False):
    try:
        service = api()
    except CannotAnswer:
        return status("needs_configuration", "missing_credential", "none")
    try:
        account = service.get("/api/me")
        if service_account and account.get("type") != "service_account":
            return status("needs_configuration", "invalid_credential")
        service.get("/api/members", page=1)
    except CannotAnswer as error:
        if "HTTP 401" in str(error):
            return status("needs_configuration", "invalid_credential")
        if "HTTP 403" in str(error):
            return status("needs_configuration", "insufficient_access")
        return status("unavailable", "provider_unavailable")
    return status("ready", "verified")


if __name__ == "__main__":
    json.dump(check(), sys.stdout)
