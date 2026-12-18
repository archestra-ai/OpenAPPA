"""Directory only. In a shared deployment the host supplies the session principal."""

from pathlib import Path
import runpy


if __name__ == "__main__":
    source = runpy.run_path(str(Path(__file__).with_name("audience-source.py")))
    source["serve"](["full-members", "group/<group-address>"], "APPA_PROVIDER_GOOGLE_WORKSPACE_DIRECTORY")
