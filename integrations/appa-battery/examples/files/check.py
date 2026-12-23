"""The connection check: does the key work, and is it the account of the person who connects it?

It prints one status object, and never a key, a name, or a response.
"""

import json
import sys

from account import Account, OtherAccount
from consult import CannotAnswer


def check():
    try:
        Account()
    except OtherAccount:
        return "needs_configuration", "token", "other_account"
    except CannotAnswer as error:
        if "is not set" in str(error):
            return "needs_configuration", "none", "missing_credential"
        if "HTTP 401" in str(error):
            return "needs_configuration", "token", "invalid_credential"
        return "unavailable", "token", "provider_unavailable"
    return "ready", "token", "verified"


if __name__ == "__main__":
    json.dump(dict(zip(("status", "authentication", "reason"), check())), sys.stdout)
