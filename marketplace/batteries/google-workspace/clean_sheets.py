"""Cleans what `get_spreadsheet` returns: only the ID of the spreadsheet, and
the name, the ID and the size of each sheet stay.

The people who can change a spreadsheet write the names of its sheets. A form
or a formula puts text into cells, and never into a name. So the names count as
trusted when nobody outside the company can change the spreadsheet, and nobody
outside did. The script asks Google Drive for that. For any other spreadsheet,
and for one whose editors Drive does not list, it gives no answer, and the
agent gets no cleaned result.

Nothing else of the structure stays: a filter, a chart or a named range can
hold text from a cell.
"""

import os

from cleaning import answer, serve
from connections import Connections
from google_client import rest_api

NAME = "google-workspace.sheet-names"
MAX_NAME = 100  # Google allows no longer name for a sheet.


def number(value):
    return isinstance(value, int) and not isinstance(value, bool) and 0 <= value < 2**53


def clean_sheet(sheet):
    about = sheet.get("properties") if isinstance(sheet, dict) else None
    if not isinstance(about, dict):
        raise ValueError("a sheet has no properties")
    kept = {}
    if number(about.get("sheetId")):
        kept["sheetId"] = about["sheetId"]
    if isinstance(about.get("title"), str) and len(about["title"]) <= MAX_NAME:
        kept["title"] = about["title"]
    grid = about.get("gridProperties")
    if isinstance(grid, dict):
        size = {name: grid[name] for name in ("rowCount", "columnCount") if number(grid.get(name))}
        if size:
            kept["gridProperties"] = size
    return {"properties": kept}


def clean(found, arguments):
    """The spreadsheet as the Sheets API gives it, as it is or under `content`."""
    if not isinstance(found, dict):
        raise ValueError("the result is no object")
    if isinstance(found.get("content"), dict) and "sheets" not in found and "spreadsheetId" not in found:
        return {"content": clean(found["content"], arguments)}
    if not ("sheets" in found or "spreadsheetId" in found):
        raise ValueError("the result is no spreadsheet")
    kept = {}
    if "spreadsheetId" in found:
        # Google was asked about the spreadsheet in the call. Another one is not what it answered for.
        if found["spreadsheetId"] != arguments.get("spreadsheetId"):
            raise ValueError("the result is about another spreadsheet")
        kept["spreadsheetId"] = found["spreadsheetId"]
    if "sheets" in found:
        if not isinstance(found["sheets"], list):
            raise ValueError("the sheets are no list")
        kept["sheets"] = [clean_sheet(sheet) for sheet in found["sheets"]]
    return kept


def respond(consult, environ, connect=rest_api, shared=False):
    def written_inside(arguments):
        """Whether only the person and the company can change the spreadsheet, and only they did."""
        file_id = arguments.get("spreadsheetId")
        if not isinstance(file_id, str) or not file_id:
            return False
        drive = Connections(environ, shared, connect).drive()
        return not drive.outsiders_text(file_id, cells=False, listed_only=True)

    return answer(consult, NAME, ("get_spreadsheet",), clean, written_inside)


def main(shared=False):
    serve(NAME, lambda consult: respond(consult, os.environ, shared=shared))


if __name__ == "__main__":
    main()
