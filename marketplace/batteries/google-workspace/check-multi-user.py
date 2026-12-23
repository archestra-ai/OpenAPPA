"""Read-only connection check for a host that serves many people."""

import json

from check import check_shared

if __name__ == "__main__":
    print(json.dumps(check_shared()))
