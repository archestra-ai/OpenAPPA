"""The battery's five Annotators for Google Drive and Google Docs. The runtime runs this
script once for each tool call it annotates, passes the consult request as
JSON on standard input, and reads one JSON answer from standard output.

  google-workspace.drive-account   a read that returns more than one file's
                                   content: it stays with the person
  google-workspace.drive-search    the same for a search, whose result also
                                   enters `suspicious`
  google-workspace.file-readers    a read of one file, or a change to it
  google-workspace.drive-readers   a new file or a copy
  google-workspace.doc-readers     a read of one Google Doc, or a change to it,
                                   through the Docs server

A read enters at the people who can already open the file. A write needs data
that everyone who can open its target may see. Only a target that the person
alone reads takes untrusted data: nobody else is reached through it. A copy or
a move also forwards the people who already read the source, because its
content reaches the target on Google's side.

connections.py says which credentials this uses. Any API error exits nonzero,
and the runtime refuses the call without guessing.
"""

import json
import os
import sys

from connections import Connections
from doc_requests import OUTSIDE, SHOWS_OTHER_FILE, SHOWS_SUGGESTION, kinds
from drive_labels import BLOCKED, Rules
from drive_sharing import CHAIN, COMPANY, PUBLIC, ROOT, SELF, widest
from google_client import rest_api

ACCOUNT = "google-workspace.drive-account"
SEARCH = "google-workspace.drive-search"
FILE = "google-workspace.file-readers"
TARGET = "google-workspace.drive-readers"
DOC = "google-workspace.doc-readers"
CHANGED = "google-workspace.changed"
# The company as the audiences of a policy name it. A deployment can map
# `internal` to other people than the Workspace, so the full members go first.
COMPANY_NAMES = ["@google-workspace:full-members", "internal"]

READS = {
    "read_file_content": {"fileId", "includeComments"},
    "download_file_content": {"fileId", "exportMimeType", "revisionId"},
    "read_doc": {"documentId", "commentsIncluded", "suggestionsViewMode"},
}
# The Docs server names a file in another argument than the Drive server.
DOC_TOOLS = {"read_doc", "update_doc"}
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
    "update_doc": {"documentId", "requests", "writeControl"},
}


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


def named_file(tool, arguments, required=False):
    """The file that a call names."""
    return text(arguments, "documentId" if tool in DOC_TOOLS else "fileId", required)


def read_audience(drive, tool, arguments):
    """Everyone who can already open what a read returns."""
    if tool not in READS or set(arguments) - READS[tool]:
        # Many files, facts about the person, or an argument that may add some.
        return SELF
    file_id = named_file(tool, arguments, required=True)
    if tool == "read_doc":
        # Every other view can show a suggestion to a person who may edit.
        suggestions = text(arguments, "suggestionsViewMode") != "PREVIEW_WITHOUT_SUGGESTIONS"
        return drive.content(file_id, comments=bool(flag(arguments, "commentsIncluded")), suggestions=suggestions)
    if tool == "read_file_content":
        return drive.content(file_id, comments=bool(flag(arguments, "includeComments")), suggestions=True)
    if text(arguments, "revisionId"):
        # Only editors can open an earlier revision.
        return SELF
    # Google does not say which formats of an export leave the comments out.
    exported = bool(text(arguments, "exportMimeType")) or drive.is_exported(file_id)
    return drive.content(file_id, comments=exported)


def write_reach(drive, tool, arguments, rules):
    """Everyone who can read a write's target, and everyone who can already
    open the content that a copy, a move or a change to a document shows to
    them, or None without one."""
    unknown = set(arguments) - WRITES[tool]
    if unknown:
        # A name this script does not read may change where the write lands.
        raise ValueError(f"{tool} arguments {sorted(unknown)} are not ones this annotator labels")
    if tool == "update_doc":
        return doc_reach(drive, named_file(tool, arguments, required=True), kinds(arguments.get("requests")))
    parent = text(arguments, "parentId")
    if tool == "create_file":
        return drive.new_file(parent or ROOT, rules.new_files_private), None
    file_id = text(arguments, "fileId", required=True)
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


def doc_reach(drive, file_id, changes):
    """`write_reach` for the changes that a call makes in a document."""
    # A shortcut does not say who reads the document that it opens.
    outside = changes & OUTSIDE or drive.is_shortcut(file_id)
    target = PUBLIC if outside else drive.named_readers(file_id) or drive.readers(file_id)
    if changes & SHOWS_OTHER_FILE:
        # The call does not say who can open that file.
        return target, SELF
    if changes & SHOWS_SUGGESTION and drive.has_viewers(file_id):
        return target, drive.content(file_id, suggestions=True)
    return target, None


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

    file_id = named_file(tool, arguments, required=bool(rules.labels) and tool in LABELLED_READS)
    unknown = set(arguments) - LABELLED_READS.get(tool, set(arguments))
    if rules.labels and unknown:
        # It may name another file than the one whose labels are checked.
        raise ValueError(f"{tool} arguments {sorted(unknown)} are not ones the label rules can check")
    level, mark = PUBLIC, None
    if rules.labels and file_id:
        shortcut = drive.is_shortcut(file_id)
        applied = None if shortcut else drive.labels(file_id)
        if applied is not None:
            level, mark = rules.verdict(applied)
        elif shortcut:
            # The file that it opens could have any of the labels, whoever owns the shortcut.
            level, mark = SELF, rules.verdict(None)[1]
        else:
            # The company's own file could have any of the labels.
            level, mark = SELF, None if drive.owned_outside(file_id) else rules.verdict(None)[1]
    if tool in LISTS and rules.limits_files():
        # A list quotes the text of many files, and labels are checked file by file.
        if arguments.get("excludeContentSnippets") is not True or set(arguments) - LISTS[tool]:
            mark = BLOCKED
    requires = {"history": [], "attention": [mark] if mark else []}

    if tool not in WRITES:
        delta = {"audience": written(limited(read_audience(drive, tool, arguments), level))}
        if tool == "search_files":
            delta["trust"] = "suspicious"
        return {"delta": delta, "requires": requires, "emits": []}
    target, source = write_reach(drive, tool, arguments, rules)
    requires["audience"] = {"contains": written(target)}
    if target != SELF:
        requires["trust"] = "trusted"
    result = {"delta": {}, "requires": requires, "emits": [CHANGED]}
    if file_id:
        # Drive answers with the title and a part of the text of the file.
        # The answer to a change can count matches in suggested text too.
        shown = drive.content(file_id, suggestions=tool == "update_doc") if source is None else source
        result["delta"] = {"audience": written(limited(shown, level))}
    if source is not None:
        result["forwards"] = {"audience": written(limited(source, level))}
    return result


def stays_with_the_person(tool, marks=()):
    """The answer that needs no check of a file."""
    delta = {"audience": [SELF]}
    if tool == "search_files":
        delta["trust"] = "suspicious"
    return {"delta": delta, "requires": {"history": [], "attention": list(marks)}, "emits": []}


def call_of(consult):
    """The tool called, its arguments, and what the policy lets this script answer."""
    if not isinstance(consult, dict) or consult.get("version") != 1:
        raise ValueError("unsupported request version")
    if consult.get("kind") != "annotation":
        raise ValueError("unexpected consult kind")
    if consult.get("name") not in (ACCOUNT, SEARCH, FILE, TARGET, DOC):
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


def is_the_members_own(drive, principal):
    """Whether a shared host gave this script the account of the member it
    serves. A personal account can have any address. For a company account the
    Directory says whose it is, and without one only the sign-in does."""
    if drive.as_key or not drive.person.domain or not drive.directory.known:
        return True
    primary = drive.directory.active_user(principal)
    return bool(primary) and primary.lower() == principal.lower() == drive.person.drive_email


def respond(consult, environ, connect=rest_api, shared=False):
    tool, arguments, declaration = call_of(consult)
    connections = Connections(environ, shared, connect)
    if not shared and not connections.credential and tool not in WRITES and not Rules(declaration.get("hint")).labels:
        # Such a read needs no check, so it also works before the person signs in.
        return stays_with_the_person(tool)
    drive = connections.drive()
    if shared and not is_the_members_own(drive, connections.principal):
        return stays_with_the_person(tool, [BLOCKED])
    return answer(drive, tool, arguments, declaration)


def main(shared=False):
    try:
        result = respond(json.load(sys.stdin), os.environ, shared=shared)
        json.dump({"version": 1, "answer": result}, sys.stdout)
        sys.stdout.write("\n")
    except Exception as error:
        print(f"google-workspace: {error}", file=sys.stderr)
        raise SystemExit(1)


if __name__ == "__main__":
    main()
