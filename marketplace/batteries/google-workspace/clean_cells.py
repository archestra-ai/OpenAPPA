"""Cleans the cells that `get_values` returns: only numbers, dates, and true
or false stay.

A cell can hold the answer of a stranger to a form, or a web page that a
formula loaded, and Drive does not say which spreadsheets collect such text. A
number, a date, and true or false cannot tell the agent what to do. So the
cells without their text count as trusted. Who may read them stays as it is.

Google gives the cells as they are shown, so a number can arrive as text:
"1,200.50", "$12", "40%". A text stays only when it is strictly a number, a
date, a time, or true or false. Every other cell becomes `null`, so that each
cell keeps its place. The name of the sheet in `range` is text too, and goes.
"""

import math
import re
import unicodedata

from cleaning import answer, serve

NAME = "google-workspace.cells-no-text"
MAX_LENGTH = 40
# Digits, or groups of three behind a first group, with a fraction, an exponent, and a percent sign.
# No letter but the `e` of an exponent. Other groups of digits could spell a text in numbers.
NUMBER = re.compile(r"(?:\d{1,3}(?:[ ,.'\u00a0\u202f]\d{3})+|\d+)(?:[.,]\d+)?(?:[eE][+-]?\d{1,3})?(?:\s?%)?")
MAX_DIGITS = 15  # A spreadsheet keeps no more of a number.
DATE = r"\d{1,4}[-/.]\d{1,2}[-/.]\d{1,4}"
TIME = r"\d{1,4}:\d{2}(?::\d{2}(?:\.\d+)?)?(?:\s?[AaPp][Mm])?"
MOMENT = re.compile(rf"(?:{DATE}|{TIME}|{DATE}[ T]{TIME}(?:Z|[+-]\d{{2}}:?\d{{2}})?)")
TRUE_OR_FALSE = ("true", "false")
# The part of a range after the name of the sheet: A1, A1:B2, A:B, 1:2.
CELLS = re.compile(r"[A-Z]{0,3}\d{0,7}(?::[A-Z]{0,3}\d{0,7})?")


def is_number(text):
    """Whether a text is a number as a spreadsheet shows one: -1,200.50, (12), 40 %, $12, 12 €."""
    if text[:1] == "(" and text[-1:] == ")":  # A negative amount in a balance sheet.
        text = text[1:-1].strip()
    sign = text[:1] if text[:1] in ("+", "-") else ""
    rest = text[len(sign) :].strip()
    if rest[:1] and unicodedata.category(rest[0]) == "Sc":  # One sign of a currency, in front or behind.
        rest = rest[1:].strip()
    elif rest[-1:] and unicodedata.category(rest[-1]) == "Sc":
        rest = rest[:-1].strip()
    return bool(NUMBER.fullmatch(rest)) and sum(mark.isdigit() for mark in rest) <= MAX_DIGITS + 3


def clean_cell(cell):
    if cell is None or isinstance(cell, bool):
        return cell
    if isinstance(cell, (int, float)):
        return cell if math.isfinite(cell) and abs(cell) < 10**MAX_DIGITS else None
    if not isinstance(cell, str) or len(cell) > MAX_LENGTH:
        return None
    text = cell.strip()
    if text == "" or text.lower() in TRUE_OR_FALSE or MOMENT.fullmatch(text) or is_number(text):
        return cell
    return None


def clean(found, _arguments=None):
    """`{"range": …, "majorDimension": …, "values": [[…]]}`, as it is or under `content`."""
    if not isinstance(found, dict):
        raise ValueError("the result is no object")
    if isinstance(found.get("content"), dict) and "values" not in found and "range" not in found:
        return {"content": clean(found["content"])}
    if not ("values" in found or "range" in found):
        raise ValueError("the result holds no cells")
    kept = {}
    cells = str(found.get("range", "")).rpartition("!")[2]
    if cells and CELLS.fullmatch(cells):
        kept["range"] = cells
    if found.get("majorDimension") in ("ROWS", "COLUMNS"):
        kept["majorDimension"] = found["majorDimension"]
    if "values" in found:
        rows = found["values"]
        if not isinstance(rows, list) or not all(isinstance(row, list) for row in rows):
            raise ValueError("the cells are no rows")
        kept["values"] = [[clean_cell(cell) for cell in row] for row in rows]
    return kept


def respond(consult):
    return answer(consult, NAME, ("get_values",), clean)


if __name__ == "__main__":
    serve(NAME, respond)
