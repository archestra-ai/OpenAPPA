"""The connection check for many people: the key must be a service account's."""

import json
import sys

from check import check

if __name__ == "__main__":
    json.dump(check(service_account=True), sys.stdout)
