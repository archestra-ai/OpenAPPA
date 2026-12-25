"""The battery's seven Annotators for Google's Drive, Docs, Sheets and Slides
servers. The runtime runs this script once for each tool call it annotates,
passes the consult request as JSON on standard input, and reads one JSON answer
from standard output.

  google-workspace.drive-account   a read that returns more than one file's
                                   content: it stays with the person
  google-workspace.drive-search    the same for a search
  google-workspace.file-readers    a read of one file, or a change to it
  google-workspace.drive-readers   a new file or a copy
  google-workspace.document-readers, spreadsheet-readers, presentation-readers
                                   the same as file-readers for a Google Doc,
                                   Sheet or Slides file, whose ID is its Drive ID

A read enters at the people who can already open the file. A write needs data
that everyone who can open its target may see. Only a target that the person
alone reads takes untrusted data: nobody else is reached through it. A copy or
a move also forwards the people who already read the source, because its
content reaches the target on Google's side.

Content that makes Google open an address needs data that everyone may see: a
formula that loads a page, or a picture that is named by its address. The
agent wrote the address. content.py finds such content.

A read of text that somebody outside the company can have written is
`suspicious`, and each change needs trusted data: such text can tell the agent
what to do. This applies where the policy lets the Annotator answer
`suspicious`. A root that repeats an Annotator with `ranks = ["trusted"]`
keeps the earlier answers: no read lowers trust, and a target that the person
alone reads takes untrusted data.

connections.py says which credentials this uses. Any API error exits nonzero,
and the runtime refuses the call without guessing.
"""

import json
import os
import sys

from changes import KINDS, Changes, addresses
from connections import Connections
from content import PLAIN, upload_kind, values_kind
from content import READS as READS_THE_FILE
from drive_labels import BLOCKED, REVIEW, Rules
from drive_sharing import CHAIN, COMPANY, GOOGLE_FORMATS, PUBLIC, ROOT, SELF, SPREADSHEET, widest
from google_client import rest_api

ACCOUNT = "google-workspace.drive-account"
SEARCH = "google-workspace.drive-search"
FILE = "google-workspace.file-readers"
TARGET = "google-workspace.drive-readers"
DOCUMENT = "google-workspace.document-readers"
SPREADSHEET = "google-workspace.spreadsheet-readers"
PRESENTATION = "google-workspace.presentation-readers"
ANNOTATORS = (ACCOUNT, SEARCH, FILE, TARGET, DOCUMENT, SPREADSHEET, PRESENTATION)
CHANGED = "google-workspace.changed"
SUSPICIOUS = "suspicious"
# The company as the audiences of a policy name it. A deployment can map
# `internal` to other people than the Workspace, so the full members go first.
COMPANY_NAMES = ["@google-workspace:full-members", "internal"]

READS = {
    "read_file_content": {"fileId", "includeComments"},
    "download_file_content": {"fileId", "exportMimeType", "revisionId"},
    "read_doc": {"documentId", "commentsIncluded", "suggestionsViewMode"},
    "get_values": {"spreadsheetId", "range"},
    "get_spreadsheet": {"spreadsheetId", "commentsIncluded", "fields", "includeGridData", "ranges"},
    "read_presentation": {"presentationId", "commentsIncluded", "fields"},
    "read_slide_page": {"presentationId", "pageId", "commentsIncluded", "fields"},
    "read_slide_page_thumbnail": {"presentationId", "pageId", "thumbnailProperties"},
}
# With rules for labels, a read may name its file and ask for quotes in no other
# way than these: the claude.ai connector also accepts `file_id`.
LABELLED_READS = {
    **READS,
    "get_file_metadata": {
        "fileId",
        "excludeContentSnippets",
        "snippetVerbosity",
        "includeRichMetadata",
        "includeExternalityState",
    },
    "get_file_permissions": {"fileId"},
    "list_file_revisions": {"fileId"},
}
LISTS = {
    "search_files": {
        "query",
        "pageToken",
        "pageSize",
        "excludeContentSnippets",
        "snippetVerbosity",
        "orderBy",
        "includeRichMetadata",
        "includeExternalityState",
    },
    "list_recent_files": {
        "orderBy",
        "pageToken",
        "pageSize",
        "excludeContentSnippets",
        "snippetVerbosity",
        "includeExternalityState",
    },
}
# The arguments of each write whose effect on readers this script knows. The
# claude.ai connector also accepts snake_case spellings, such as `parent_id`,
# so any other name refuses the call.
WRITES = {
    "create_file": {
        "title",
        "mimeType",
        "contentMimeType",
        "content",
        "base64Content",
        "textContent",
        "parentId",
        "disableConversionToGoogleType",
    },
    "copy_file": {"fileId", "title", "parentId"},
    # `downloadRestriction` is left out: lifting it lets readers copy the
    # content out of Drive.
    "update_file": {
        "fileId",
        "title",
        "parentId",
        "inheritedPermissionsDisabled",
        "writersCanShare",
        "description",
        "starred",
        "folderColorRgb",
        "readOnly",
        "readOnlyReason",
        "etag",
    },
    "upload_file_revision": {"fileId", "contentMimeType", "textContent", "base64Content", "etag"},
    "copy_sheet_to_another_spreadsheet": {"spreadsheetId", "sheetId", "destinationSpreadsheetId"},
    # A reply is text in the file, for everyone who can open it.
    "add_comment_reply": {"fileId", "commentId", "replyContent"},
    "resolve_comment_thread": {"fileId", "commentId", "operation"},
}
COMMENTS = ("add_comment_reply", "resolve_comment_thread")
# Changes inside one Google Doc, Sheet or Slides file.
EDITS = {
    "update_doc": {"documentId", "requests", "writeControl"},
    "update_spreadsheet": {"spreadsheetId", "requests", "writeControl"},
    "update_values": {"spreadsheetId", "range", "values"},
    "update_formulas": {"spreadsheetId", "range", "formulas"},
    "append_values": {"spreadsheetId", "range", "values"},
    "batch_clear_values": {"spreadsheetId", "ranges"},
    "insert_dimension": {"spreadsheetId", "sheetId", "dimension", "startIndex", "endIndex", "inheritFromBefore"},
    "update_presentation": {"presentationId", "requests", "writeControl"},
}
WRITES.update(EDITS)


def file_argument(tool):
    """The argument that names the file. Every Google editor uses its Drive ID."""
    known = READS.get(tool) or WRITES.get(tool) or ()
    return next((name for name in ("documentId", "spreadsheetId", "presentationId") if name in known), "fileId")


def text(arguments, key, required=False):
    value = arguments.get(key)
    if value is None or value == "":
        if required:
            raise ValueError(f"the call names no {key}")
        return None
    if not isinstance(value, str):
        raise ValueError(f"{key} must be a string")
    return value


def flag(arguments, key):
    value = arguments.get(key)
    if value is not None and not isinstance(value, bool):
        raise ValueError(f"{key} must be a boolean")
    return value


def read_audience(drive, tool, arguments):
    """Everyone who can already open what a read returns."""
    if tool not in READS or set(arguments) - READS[tool]:
        # Many files, facts about the person, or an argument that may add some.
        return SELF
    file_id = text(arguments, file_argument(tool), required=True)
    if tool == "read_file_content":
        return drive.content(file_id, comments=bool(flag(arguments, "includeComments")), suggestions=True)
    if tool != "download_file_content":
        suggestions = text(arguments, "suggestionsViewMode") != "PREVIEW_WITHOUT_SUGGESTIONS"
        return drive.content(file_id, comments=bool(flag(arguments, "commentsIncluded")), suggestions=suggestions)
    if text(arguments, "revisionId"):
        # Only editors can open an earlier revision.
        return SELF
    # Google does not say which formats of an export leave the comments out.
    exported = bool(text(arguments, "exportMimeType")) or drive.is_exported(file_id)
    return drive.content(file_id, comments=exported)


def outsiders_text(drive, tool, arguments, rules):
    """Whether a read returns text that somebody outside the company can have
    written. Only a read of the content of one file is asked: a list and the
    facts about a file hold names, and a few words of text."""
    if tool not in READS:
        return False
    if set(arguments) - READS[tool]:
        # The script does not know what such a read returns.
        return True
    file_id = text(arguments, file_argument(tool), required=True)
    cells = not rules.spreadsheets_trusted and tool != "read_slide_page_thumbnail"
    if tool == "read_file_content":
        return drive.outsiders_text(file_id, bool(flag(arguments, "includeComments")), True, cells)
    if tool == "download_file_content":
        # An earlier version holds what anybody wrote who could change the file then.
        exported = bool(text(arguments, "exportMimeType")) or drive.is_exported(file_id)
        return bool(text(arguments, "revisionId")) or drive.outsiders_text(file_id, exported, exported, cells)
    suggestions = text(arguments, "suggestionsViewMode") != "PREVIEW_WITHOUT_SUGGESTIONS"
    return drive.outsiders_text(file_id, bool(flag(arguments, "commentsIncluded")), suggestions, cells)


def write_reach(drive, tool, arguments, rules):
    """Everyone who can read a write's target, and everyone who can already
    open the content that a copy or a move carries, or None without one."""
    unknown = set(arguments) - WRITES[tool]
    if unknown:
        # A name this script does not read may change where the write lands.
        raise ValueError(f"{tool} arguments {sorted(unknown)} are not ones this annotator labels")
    parent = text(arguments, "parentId")
    if tool == "create_file":
        return drive.new_file(parent or ROOT, rules.new_files_private), None
    file_id = text(arguments, file_argument(tool), required=True)
    if tool in EDITS:
        return drive.named_readers(file_id) or drive.readers(file_id), None
    if tool == "copy_sheet_to_another_spreadsheet":
        target = text(arguments, "destinationSpreadsheetId", required=True)
        return drive.readers(target), drive.content_readers(file_id)
    if tool == "copy_file":
        private = rules.new_files_private
        target = drive.new_file(parent, private) if parent else drive.copy(file_id, private)
        return target, drive.content_readers(file_id)
    if flag(arguments, "writersCanShare"):
        # Any writer may then share the file with anyone.
        return PUBLIC, drive.content_readers(file_id) if parent else None
    if parent:
        # A move adds the folder's readers to the file's own. Those who can do
        # more than view the folder also see the file's comments.
        comments = drive.readers(parent, beyond_view=True) != SELF
        target = widest(drive.readers(file_id), drive.readers(parent))
        return target, drive.content_readers(file_id, comments=comments)
    if flag(arguments, "inheritedPermissionsDisabled") is False:
        # A folder that inherits again gains its parent's readers, as in a move.
        target = widest(drive.readers(file_id), drive.inherited(file_id))
        return target, drive.content_readers(file_id)
    return drive.named_readers(file_id) or drive.readers(file_id), None


class Refusal(Exception):
    """The call cannot be right as it is. The agent is told which arguments to
    change, and the session stays as it was."""

    def __init__(self, *arguments):
        super().__init__(f"the call names nothing that the person can open in {', '.join(arguments)}")
        self.arguments = list(arguments)


def narrowest(*audiences):
    """The audience that is inside each of these, without the ones that are
    None. A list of readers and a level can overlap in a way that only the
    person is sure to be in."""
    known = [audience for audience in audiences if audience is not None]
    lists = {audience for audience in known if audience not in CHAIN}
    levels = [audience for audience in known if audience in CHAIN]
    if not lists:
        return min(levels, key=CHAIN.index) if levels else None
    return lists.pop() if len(lists) == 1 and set(levels) <= {PUBLIC} else SELF


def label_of(drive, rules, file_id):
    """The level and the mark that the label rules give one file."""
    shortcut = drive.is_shortcut(file_id)
    applied = None if shortcut else drive.labels(file_id)
    if applied is not None:
        return rules.verdict(applied)
    if shortcut:
        # The file that it opens could have any of the labels, whoever owns the shortcut.
        return SELF, rules.verdict(None)[1]
    # The company's own file could have any of the labels.
    return SELF, None if drive.owned_outside(file_id) else rules.verdict(None)[1]


def strictest(*marks):
    """The mark that asks for most, or None."""
    return BLOCKED if BLOCKED in marks else REVIEW if REVIEW in marks else None


class Reach:
    """What a write does besides changing its target."""

    def __init__(self, target, source):
        self.target = target  # Everyone who can read the target.
        self.source = source  # Everyone who can already open stored content that the write sends on, or None.
        self.tells = False  # The answer holds the comments of the file.
        self.outsiders = False  # Stored text that the write sends on can be an outsider's.
        self.marks = []  # What the label rules ask for other files that the call names.


def content_reach(drive, tool, arguments, target, source, rules, marks_trust):
    """The reach of a write, with what its content does: see content.py.

    The agent wrote each address that the content opens, so the session may
    hold only what everyone may read. Content that can read the file it is in
    sends what is there too, also what a later call writes. The readers of that
    file are therefore forwarded, and the call passes only for a file that
    everyone may read.

    A copy, and a change that puts the content of another file into this one,
    send stored text on. The person owns the result, so a later read of it
    says nothing about who wrote that text. The call therefore forwards it as
    an outsider's where it can be one."""
    reach = Reach(target, source)
    file_id = None if tool == "create_file" else text(arguments, file_argument(tool))
    cells = not rules.spreadsheets_trusted
    kind = PLAIN
    # Who can already open the file that such content is in.
    inside = None

    def other(name, text, title):
        """Another file whose content the call sends on: its readers, as its labels limit them.
        `text` says that its text shows up in this file, and `title` that only its title does:
        the people who can change a spreadsheet write its title, and no stranger does."""
        level, mark = label_of(drive, rules, name) if rules.labels else (PUBLIC, None)
        reach.marks.append(mark)
        if (text or title) and marks_trust and drive.outsiders_text(name, cells=cells and text):
            reach.outsiders = True
        return limited(drive.content_readers(name), level)

    if tool in ("update_values", "append_values", "update_formulas"):
        kind = values_kind(arguments)
    elif tool == "create_file":
        kind = upload_kind(arguments)
    elif tool == "upload_file_revision":
        # Google turns an upload into a document again only when the file is one. A file that
        # Drive does not show counts as a spreadsheet, the kind that does most with an upload.
        kept = (drive.format(file_id) or GOOGLE_FORMATS).startswith(GOOGLE_FORMATS)
        kind = upload_kind(arguments, drive.format(file_id) or SPREADSHEET) if kept else PLAIN
    elif tool == "copy_file":
        kind = READS_THE_FILE if drive.copies_formulas(file_id) else PLAIN
        # A copy of a spreadsheet stays one, and each read of its cells is an outsider's text again.
        # A copy can keep the suggestions of a document. Google's server copies no comments.
        reach.outsiders = marks_trust and drive.outsiders_text(file_id, suggestions=True, cells=False)
    elif tool == "copy_sheet_to_another_spreadsheet":
        destination = text(arguments, "destinationSpreadsheetId", required=True)
        # The formulas of the sheet can read the other sheets of the spreadsheet that it lands in.
        kind = READS_THE_FILE if drive.copies_formulas(file_id) else PLAIN
        inside = drive.content_readers(destination) if kind else None
        # The sheet lands in a spreadsheet, whose cells are an outsider's text again at each read.
        # Its name is not, and neither are its cells where the company trusts its spreadsheets.
        reach.outsiders = marks_trust and drive.outsiders_text(file_id, cells=False)
        if rules.labels:
            reach.marks.append(label_of(drive, rules, destination)[1])
    elif tool in COMMENTS:
        # Google answers with the thread, and sends a reply to each address in it.
        reach.tells = True
        named = addresses(arguments.get("replyContent"))
        if named and not drive.all_read(file_id, named):
            reach.target = PUBLIC
    elif tool in KINDS:
        changes = Changes(tool, arguments.get("requests", []))
        kind, reach.tells = changes.kind, changes.tells
        # The content of another file goes into this one, as in a copy.
        sent = (other(name, name in changes.texts, name in changes.titles) for name in sorted(changes.sources))
        reach.source = narrowest(reach.source, *sent)
        if changes.from_elsewhere:
            # The call does not name the place, so nobody looked at who wrote what comes from it.
            reach.source = SELF
            reach.outsiders = reach.outsiders or marks_trust
        if changes.accepts_suggestion:
            # The people who only view the file do not see a suggestion before it is accepted.
            reach.source = narrowest(reach.source, drive.content(file_id, suggestions=True))
            reach.outsiders = reach.outsiders or (marks_trust and drive.outsiders_comment(file_id))
        if changes.people and not drive.all_read(file_id, changes.people):
            # Google sends the text to each address in it. For somebody who cannot open the file, that is sharing.
            reach.target = PUBLIC
    if kind == READS_THE_FILE:
        if inside is None:
            # A new file and a copy have the readers of the place that they land in.
            inside = reach.target if tool in ("create_file", "copy_file") else drive.content(file_id)
        reach.source = narrowest(reach.source, inside)
    if kind:
        reach.target = PUBLIC
    return reach


def limited(audience, level):
    """An audience that a label narrows. A list of readers fits inside no level
    but `public`."""
    if level == PUBLIC or audience == SELF:
        return audience
    if audience in CHAIN:
        return min(audience, level, key=CHAIN.index)
    return SELF


def answer(drive, tool, arguments, declaration):
    """What a call needs, and who its result or its content is for."""
    rules = Rules(declaration.get("hint"))
    names = declaration["audiences"]

    def written(audience):
        """An audience in the answer grammar: the bare `public`, or a list."""
        if audience == PUBLIC:
            return PUBLIC
        if audience == COMPANY:
            return [next(name for name in COMPANY_NAMES if name in names)]
        return [audience if audience == SELF else f"@google-workspace:{audience}"]

    file_id = text(arguments, file_argument(tool), required=bool(rules.labels) and tool in LABELLED_READS)
    unknown = set(arguments) - LABELLED_READS.get(tool, set(arguments))
    if rules.labels and unknown:
        # It may name another file than the one whose labels are checked.
        raise ValueError(f"{tool} arguments {sorted(unknown)} are not ones the label rules can check")
    level, mark = label_of(drive, rules, file_id) if rules.labels and file_id else (PUBLIC, None)
    if tool in LISTS and rules.limits_files():
        # A list quotes the text of many files, and labels are checked file by file.
        if arguments.get("excludeContentSnippets") is not True or set(arguments) - LISTS[tool]:
            mark = BLOCKED
    requires = {"history": [], "attention": [mark] if mark else []}
    # Whether the policy lets this Annotator say that a text is an outsider's.
    marks_trust = SUSPICIOUS in (declaration.get("trust_ranks") or [])
    if file_id and (tool in READS or tool in WRITES):
        drive.prepare(file_id, versions=marks_trust and tool in READS)
    if file_id and (tool in READS or tool in WRITES) and not drive.as_key and not drive.found(file_id):
        # Google would refuse the call too. Without this, a read of a file ID with a typing
        # error would first make the session the person's alone.
        raise Refusal(file_argument(tool))

    if tool not in WRITES:
        delta = {"audience": written(limited(read_audience(drive, tool, arguments), level))}
        if marks_trust and outsiders_text(drive, tool, arguments, rules):
            delta["trust"] = SUSPICIOUS
        return {"delta": delta, "requires": requires, "emits": []}
    reach = content_reach(drive, tool, arguments, *write_reach(drive, tool, arguments, rules), rules, marks_trust)
    target, source, tells = reach.target, reach.source, reach.tells
    mark = strictest(mark, *reach.marks)
    requires["attention"] = [mark] if mark else []
    requires["audience"] = {"contains": written(target)}
    if target != SELF or marks_trust:
        # An outsider's text can tell the agent to change the person's own files too.
        requires["trust"] = "trusted"
    result = {"delta": {}, "requires": requires, "emits": [CHANGED]}
    if file_id:
        # Drive answers with the title and a part of the text of the file. The
        # editors say how often a text occurs in it.
        shown = drive.content(file_id, comments=tells) if source is None else source
        if tells and source is not None:
            shown = narrowest(shown, drive.content_readers(file_id, comments=True))
        result["delta"] = {"audience": written(limited(shown, level))}
        if marks_trust and (reach.outsiders or (tells and drive.outsiders_text(file_id, comments=True, cells=False))):
            # The comments in the answer, or the text of a copy, can be an outsider's.
            result["delta"]["trust"] = SUSPICIOUS
    if source is not None:
        result["forwards"] = {"audience": written(limited(source, level))}
        if reach.outsiders:
            result["forwards"]["trust"] = SUSPICIOUS
    return result


def stays_with_the_person(tool, marks=(), declaration=None):
    """The answer that needs no check of a file. Nobody looked at who wrote the content of a file,
    so it counts as an outsider's where the policy lets the Annotator say so."""
    delta = {"audience": [SELF]}
    if tool in READS and SUSPICIOUS in ((declaration or {}).get("trust_ranks") or []):
        delta["trust"] = SUSPICIOUS
    return {"delta": delta, "requires": {"history": [], "attention": list(marks)}, "emits": []}


def call_of(consult):
    """The tool called, its arguments, and what the policy lets this script answer."""
    if not isinstance(consult, dict) or consult.get("version") != 1:
        raise ValueError("unsupported request version")
    if consult.get("kind") != "annotation":
        raise ValueError("unexpected consult kind")
    if consult.get("name") not in ANNOTATORS:
        raise ValueError(f"unexpected annotator name {consult.get('name')!r}")
    artifact = consult.get("artifact")
    args = artifact.get("args") if isinstance(artifact, dict) else None
    tool = args.get("name") if isinstance(args, dict) else None
    arguments = args.get("arguments") if isinstance(args, dict) else None
    if not isinstance(tool, str) or not isinstance(arguments, dict):
        raise ValueError("the call's name or arguments are missing")
    declaration = consult.get("declaration") or {}
    audiences = declaration.get("audiences")
    names_company = isinstance(audiences, list) and bool(set(COMPANY_NAMES) & set(audiences))
    if not isinstance(audiences, list) or SELF not in audiences or not (names_company or consult["name"] == SEARCH):
        # A policy and a script of different versions, refused before any
        # credential is read. Status 2 tells it apart from a provider failure.
        print(f"{consult['name']}: the policy admits {audiences!r}, which this script cannot answer with", file=sys.stderr)
        raise SystemExit(2)
    return tool.rsplit("/", 1)[-1], arguments, declaration


def is_the_members_own(drive, connections):
    """Whether a shared host gave this script the account of the member it
    serves. A personal account can have any address. For a company account the
    Directory says whose it is, and without one only the sign-in does. A service
    account that asks as itself without a sign-in names no account to compare."""
    principal = connections.principal
    unnamed = drive.as_key and not connections.account
    if unnamed or not drive.person.domain or not drive.directory.known:
        return True
    primary = drive.directory.active_user(principal)
    return bool(primary) and primary.lower() == principal.lower() == drive.person.drive_email


def respond(consult, environ, connect=rest_api, shared=False):
    tool, arguments, declaration = call_of(consult)
    connections = Connections(environ, shared, connect)
    if not shared and not connections.credential and tool not in WRITES and not Rules(declaration.get("hint")).labels:
        # Such a read needs no check, so it also works before the person signs in.
        return stays_with_the_person(tool, declaration=declaration)
    drive = connections.drive()
    if shared and not is_the_members_own(drive, connections):
        return stays_with_the_person(tool, [BLOCKED], declaration)
    return answer(drive, tool, arguments, declaration)


def main(shared=False):
    try:
        result = respond(json.load(sys.stdin), os.environ, shared=shared)
        json.dump({"version": 1, "answer": result}, sys.stdout)
        sys.stdout.write("\n")
    except Refusal as refusal:
        print(f"google-workspace: {refusal}", file=sys.stderr)
        json.dump({"version": 1, "refusal": {"retry": "revise", "arguments": refusal.arguments}}, sys.stdout)
        sys.stdout.write("\n")
    except Exception as error:
        print(f"google-workspace: {error}", file=sys.stderr)
        raise SystemExit(1)


if __name__ == "__main__":
    main()
