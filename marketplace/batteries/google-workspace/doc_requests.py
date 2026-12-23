"""What the changes in one `update_doc` call can reach.

Google's Docs server passes a list of `documents.batchUpdate` requests on. Most
of them stay inside the document, so its readers are all that counts. A few
reach further, and a kind that is not listed here refuses the call: Google adds
new ones, and somebody has to look at each first.
"""

# These change only what the readers of the document see.
INSIDE = {
    "replaceAllText",
    "insertText",
    "updateTextStyle",
    "createParagraphBullets",
    "deleteParagraphBullets",
    "createNamedRange",
    "deleteNamedRange",
    "updateParagraphStyle",
    "deleteContentRange",
    "insertTable",
    "insertTableRow",
    "insertTableColumn",
    "deleteTableRow",
    "deleteTableColumn",
    "insertPageBreak",
    "deletePositionedObject",
    "updateTableColumnProperties",
    "updateTableCellStyle",
    "updateTableRowStyle",
    "updateDocumentStyle",
    "mergeTableCells",
    "unmergeTableCells",
    "createHeader",
    "createFooter",
    "createFootnote",
    "replaceNamedRangeContent",
    "updateSectionStyle",
    "insertSectionBreak",
    "deleteHeader",
    "deleteFooter",
    "pinTableHeaderRows",
    "addDocumentTab",
    "deleteTab",
    "updateDocumentTabProperties",
    "updateNamedStyle",
    "insertDate",
    "rejectSuggestion",
    "deleteSuggestion",
}
# Google fetches an image from the address that the call gives, so whoever runs
# that address reads it. Google does not say whether it tells a person that a
# document names them.
OUTSIDE = {"insertInlineImage", "replaceImage", "insertPerson"}
# Viewers do not see a suggestion until somebody accepts it.
SHOWS_SUGGESTION = {"acceptSuggestion"}
# Google can show the title of the file that such a link opens.
SHOWS_OTHER_FILE = {"insertRichLink"}
# Google does not say whether it opens another address to show such a link.
FILE_ADDRESSES = ("https://docs.google.com/", "https://drive.google.com/")
KNOWN = INSIDE | OUTSIDE | SHOWS_SUGGESTION | SHOWS_OTHER_FILE
# Known, and refused: a comment can send a notification, and its text can name
# more people. The battery leaves comments out on the Drive server too.
COMMENTS = {"insertComment", "addCommentReply", "updateCommentPost", "deleteComment", "deleteCommentReply"}


def opens_a_file(link):
    properties = link.get("richLinkProperties") if isinstance(link, dict) else None
    address = properties.get("uri") if isinstance(properties, dict) else None
    return isinstance(address, str) and address.startswith(FILE_ADDRESSES)


def kinds(requests):
    """The kinds of change that a call asks for."""
    if requests is None:
        return set()
    if not isinstance(requests, list):
        raise ValueError("requests must be a list")
    found = set()
    for request in requests:
        # Google accepts one change in each request. With two names, this script
        # and Google could each read another one.
        if not isinstance(request, dict) or len(request) != 1:
            raise ValueError("each request must name exactly one change")
        found.update(request)
        if "insertRichLink" in request and not opens_a_file(request["insertRichLink"]):
            raise ValueError("insertRichLink may only link to a file on docs.google.com or drive.google.com")
    if found & COMMENTS:
        raise ValueError("this battery does not let an agent write, answer or remove comments in a document")
    if found - KNOWN:
        raise ValueError(f"update_doc requests {sorted(found - KNOWN)} are not ones this annotator labels")
    return found
