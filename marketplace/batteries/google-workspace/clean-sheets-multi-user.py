"""The sanitizer for the names of sheets, for a host that serves many people.
The host says who a session acts for and gives the script that person's own
sign-in, or else one key for everyone. A sign-in saved on the host's computer
is never used."""

from pathlib import Path
import runpy
import sys

if __name__ == "__main__":
    folder = Path(__file__).resolve().parent
    # The scripts load their shared modules from this folder.
    sys.path.insert(0, str(folder))
    runpy.run_path(str(folder / "clean_sheets.py"))["main"](shared=True)
