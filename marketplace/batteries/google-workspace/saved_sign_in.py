"""The Google sign-in of the person at this computer.

`sign_in.py` keeps it in the system's own password store: the Keychain on
macOS, the Secret Service on Linux. It is never written to a file. Without
one, the sign-in of `gcloud auth application-default login` serves.

Only a single-user target may ask for it: on a shared host it would be
somebody else's.
"""

import base64
import os
import subprocess
import sys
from pathlib import Path

SERVICE = "appa-google-workspace"
ACCOUNT = "google-sign-in"
READ_SECONDS = 5
# The system can ask the person to allow a change.
CHANGE_SECONDS = 120
HOW = {
    "darwin": {
        "load": ["security", "find-generic-password", "-s", SERVICE, "-a", ACCOUNT, "-w"],
        # `security` reads the command from its standard input, so the sign-in
        # never shows in the list of processes.
        "save": ["security", "-i"],
        "line": f"add-generic-password -U -s {SERVICE} -a {ACCOUNT} -w {{}}\n",
        "forget": ["security", "delete-generic-password", "-s", SERVICE, "-a", ACCOUNT],
    },
    "linux": {
        "load": ["secret-tool", "lookup", "service", SERVICE, "account", ACCOUNT],
        "save": ["secret-tool", "store", "--label", "OpenAPPA: Google sign-in", "service", SERVICE, "account", ACCOUNT],
        "line": "{}",
        "forget": ["secret-tool", "clear", "service", SERVICE, "account", ACCOUNT],
    },
}


class NoStore(RuntimeError):
    """This system has no password store that the scripts can use."""


def store(step, environ, run, text=None):
    how = HOW.get("linux" if sys.platform.startswith("linux") else sys.platform)
    if how is None:
        raise NoStore("this system has no password store that the battery can use")
    try:
        seconds = READ_SECONDS if step == "load" else CHANGE_SECONDS
        return run(how[step], input=text, capture_output=True, text=True, timeout=seconds, env=environ, check=False)
    except (OSError, subprocess.TimeoutExpired) as error:
        raise NoStore(f"the system's password store did not answer: {type(error).__name__}") from error


def save(sign_in, environ=None, run=subprocess.run):
    environ = os.environ if environ is None else environ
    how = HOW.get("linux" if sys.platform.startswith("linux") else sys.platform, {})
    # Base64 has no character that the store's command line would read.
    line = how.get("line", "{}").format(base64.b64encode(sign_in.encode()).decode())
    # `security -i` reports success for a command that failed, so read it back.
    store("save", environ, run, line)
    if load(environ, run) != sign_in:
        raise NoStore("the system's password store did not keep the sign-in")


def load(environ=None, run=subprocess.run):
    """The saved sign-in, or None."""
    environ = os.environ if environ is None else environ
    try:
        found = store("load", environ, run)
    except NoStore:
        return None
    if found.returncode != 0 or not found.stdout.strip():
        return None
    try:
        return base64.b64decode(found.stdout.strip(), validate=True).decode()
    except ValueError:
        return None


def forget(environ=None, run=subprocess.run):
    return store("forget", os.environ if environ is None else environ, run).returncode == 0


def gcloud_sign_in(environ):
    root = environ.get("CLOUDSDK_CONFIG")
    if not root:
        home = environ.get("APPDATA") if os.name == "nt" else environ.get("HOME")
        if not home:
            return None
        root = Path(home) / "gcloud" if os.name == "nt" else Path(home) / ".config" / "gcloud"
    try:
        return (Path(root) / "application_default_credentials.json").read_text(encoding="utf-8")
    except OSError:
        return None


def local_sign_in(environ):
    return load(environ) or gcloud_sign_in(environ)
