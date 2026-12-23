"""Directory only. In a shared deployment the host supplies the session principal,
and the readers of a file: this credential opens nobody's Drive."""

from pathlib import Path
import runpy


if __name__ == "__main__":
    source = runpy.run_path(str(Path(__file__).with_name("audience-source.py")))
    source["serve"](["full-members", "group/<group-address>", "file/<file-id>"], "APPA_PROVIDER_GOOGLE_WORKSPACE_DIRECTORY")
