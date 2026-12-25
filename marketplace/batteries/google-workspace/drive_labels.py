"""The deployment's rules for Drive, one on each line of an Annotator's hint:

  label <label ID>[/<choice ID>]: self | company | review | blocked
  new files: company
  spreadsheets: trusted

`new files: private` says what is the rule without it, and stays accepted.
"""

import re

from drive_sharing import COMPANY, PUBLIC, SELF

BLOCKED = "blocked"
REVIEW = "google-workspace-review"
LABEL = re.compile(r"label ([A-Za-z0-9]+(?:/[A-Za-z0-9_]+)?): (self|company|review|blocked)")


class Rules:
    def __init__(self, hint):
        self.labels = []
        # Google keeps a new file private to its owner, unless the company's administrator changed that.
        self.new_files_private = True
        # Whether the cells of a spreadsheet count as text of its editors only.
        self.spreadsheets_trusted = False
        for line in filter(None, map(str.strip, (hint or "").splitlines())):
            rule = LABEL.fullmatch(line)
            if rule:
                self.labels.append(rule.groups())
            elif line == "new files: private":
                self.new_files_private = True
            elif line == "new files: company":
                self.new_files_private = False
            elif line == "spreadsheets: trusted":
                self.spreadsheets_trusted = True
            else:
                # A rule that is not understood may be one that forbids the call.
                raise ValueError(f"the hint has an unknown rule: {line!r}")

    def verdict(self, applied):
        """The level and the mark that the strictest matching rule asks for.
        `applied` is None where the file's labels are unknown: every rule then
        matches. A label only makes a check stricter."""
        actions = {action for label, action in self.labels if applied is None or label in applied}
        mark = BLOCKED if "blocked" in actions else REVIEW if "review" in actions else None
        # Content that needs a person's approval is not the company's to pass on.
        level = SELF if mark or "self" in actions else COMPANY if "company" in actions else PUBLIC
        return level, mark

    def limits_files(self):
        """True where a rule keeps some files from being read without approval."""
        return any(action in ("review", "blocked") for _, action in self.labels)
