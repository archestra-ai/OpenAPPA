"""What each kind of change does in a call that holds a list of changes:
`update_doc`, `update_spreadsheet` and `update_presentation`.

A kind that is not listed here refuses the call, so a kind that Google adds
later cannot go by unnoticed.
"""

import re
import urllib.parse

from content import LOADS, PLAIN, READS, cell_kind, table_kind

EMAIL = re.compile(r"[\w.!#$%&'*+/=?^`{|}~-]+@[\w-]+(?:\.[\w-]+)+")
FILE_ID = re.compile(r"[\w-]{1,200}")
# The places in an address of Google that name a file in Drive.
IN_PATH = re.compile(r"/(?:d|folders)/([^/]+)")

# Only formatting, layout, and text that is in the call.
DOCUMENT_PLAIN = frozenset(
    """insertText updateTextStyle createParagraphBullets deleteParagraphBullets createNamedRange deleteNamedRange
    updateParagraphStyle deleteContentRange insertTable insertTableRow insertTableColumn deleteTableRow
    deleteTableColumn insertPageBreak deletePositionedObject updateTableColumnProperties updateTableCellStyle
    updateTableRowStyle updateDocumentStyle mergeTableCells unmergeTableCells createHeader createFooter createFootnote
    replaceNamedRangeContent updateSectionStyle insertSectionBreak deleteHeader deleteFooter pinTableHeaderRows
    addDocumentTab deleteTab updateDocumentTabProperties updateNamedStyle insertDate rejectSuggestion
    deleteSuggestion""".split()
)
SPREADSHEET_PLAIN = frozenset(
    """updateSpreadsheetProperties updateSheetProperties updateDimensionProperties updateNamedRange repeatCell
    addNamedRange deleteNamedRange addSheet deleteSheet autoFill cutPaste copyPaste mergeCells unmergeCells
    updateBorders updateCells addFilterView appendCells clearBasicFilter deleteDimension deleteEmbeddedObject
    deleteFilterView insertDimension insertRange moveDimension updateEmbeddedObjectPosition updateFilterView
    deleteRange appendDimension addConditionalFormatRule updateConditionalFormatRule deleteConditionalFormatRule
    sortRange setDataValidation setBasicFilter addProtectedRange updateProtectedRange deleteProtectedRange
    autoResizeDimensions addChart updateChartSpec updateBanding addBanding deleteBanding createDeveloperMetadata
    randomizeRange addDimensionGroup deleteDimensionGroup updateDimensionGroup updateEmbeddedObjectBorder addSlicer
    updateSlicerSpec deleteDataSource cancelDataSourceRefresh addTable updateTable deleteTable deleteComment
    deleteCommentReply""".split()
)
PRESENTATION_PLAIN = frozenset(
    """createSlide createShape createTable insertText insertTableRows insertTableColumns deleteTableRow
    deleteTableColumn deleteObject updatePageElementTransform updateSlidesPosition deleteText createLine
    updateShapeProperties updateImageProperties updateVideoProperties updatePageProperties updateTableCellProperties
    updateLineProperties createParagraphBullets duplicateObject updateTextStyle deleteParagraphBullets
    updateParagraphStyle updateTableBorderProperties updateTableColumnProperties updateTableRowProperties
    mergeTableCells unmergeTableCells groupObjects ungroupObjects updatePageElementAltText updateSlideProperties
    updatePageElementsZOrder updateLineCategory rerouteLine updateAudioProperties deleteComment
    deleteCommentReply""".split()
)

# Google answers with stored text: what a comment says, the name of a copy, or a rule with its formula.
TELLING = frozenset(
    """addCommentReply updateCommentPost insertComment duplicateSheet duplicateFilterView updateDeveloperMetadata
    deleteDeveloperMetadata addDataSource updateDataSource refreshDataSource findReplace
    updateConditionalFormatRule deleteConditionalFormatRule""".split()
)
# Sends an email to a person that the text names.
NOTIFYING = frozenset("insertComment addCommentReply updateCommentPost insertPerson".split())
# Google loads this address. So whatever is in the address goes to that website.
LOADING = frozenset("insertInlineImage replaceImage createImage replaceAllShapesWithImage".split())
# The content of another file in Drive goes into this one: which field names that file.
COPYING = {
    "createSheetsChart": "spreadsheetId",
    "replaceAllShapesWithSheetsChart": "spreadsheetId",
    "importSlides": "sourcePresentationId",
    "createAudio": "sourceAudioId",
}
# The content comes from a place that the call does not name, or that is not a file.
FROM_ELSEWHERE = frozenset("addDataSource updateDataSource refreshDataSource refreshSheetsChart".split())
# Builds new cell text from the old one. The result can be a formula that nobody wrote in this call.
REBUILDING = frozenset("findReplace textToColumns".split())

DOCUMENT_KINDS = DOCUMENT_PLAIN | {
    *("replaceAllText", "insertInlineImage", "replaceImage", "insertPerson", "insertRichLink", "insertComment"),
    *("addCommentReply", "updateCommentPost", "acceptSuggestion"),
}
SPREADSHEET_KINDS = SPREADSHEET_PLAIN | {
    *("findReplace", "textToColumns", "pasteData", "duplicateSheet", "duplicateFilterView", "deleteDuplicates"),
    *("trimWhitespace", "updateDeveloperMetadata", "deleteDeveloperMetadata", "addDataSource", "updateDataSource"),
    *("refreshDataSource", "insertComment", "addCommentReply", "updateCommentPost"),
}
PRESENTATION_KINDS = PRESENTATION_PLAIN | {
    *("replaceAllText", "createImage", "replaceImage", "replaceAllShapesWithImage", "createVideo", "createSheetsChart"),
    *("replaceAllShapesWithSheetsChart", "refreshSheetsChart", "importSlides", "createAudio", "insertComment"),
    *("addCommentReply", "updateCommentPost"),
}
# Fields that load a picture, wherever they stand, and one that lets formulas load websites.
LOADING_FIELDS = {"contentUrl", "imageUrl", "sourceUrl"}
SPREADSHEET_FIELDS = {"chipRuns", "importFunctionsExternalUrlAccessAllowed"}
# A table, a chart, a formula, or a sheet can be fed from a data source such as BigQuery, in any kind of
# change. Each field for that has "dataSource" in its name. These two kinds only stop or remove one.
DATA_SOURCE = "datasource"
DATA_SOURCE_PLAIN = frozenset("deleteDataSource cancelDataSourceRefresh".split())

KINDS = {
    "update_doc": DOCUMENT_KINDS,
    "update_spreadsheet": SPREADSHEET_KINDS,
    "update_presentation": PRESENTATION_KINDS,
}


def keys_in(value):
    """Every field name in a change, however deep. Google also reads a field under the name with
    underscores, such as `content_url`. The script knows the other names, so such a name refuses the
    call."""
    if isinstance(value, dict):
        for name, part in value.items():
            if "_" in name:
                raise ValueError("a change names a field in a way this annotator does not know")
            yield name
            yield from keys_in(part)
    elif isinstance(value, list):
        for part in value:
            yield from keys_in(part)


def addresses(value):
    """Every email address in the texts of a change."""
    if isinstance(value, dict):
        value = list(value.values())
    if isinstance(value, list):
        return {address for part in value for address in addresses(part)}
    return {address.lower().lstrip("+") for address in EMAIL.findall(value)} if isinstance(value, str) else set()


def cells_in(value, name=None):
    """The worst that any text in a change to a spreadsheet can do as a cell.
    A `formulaValue` is a formula whatever it starts with."""
    if isinstance(value, dict):
        return max((cells_in(part, key) for key, part in value.items()), default=PLAIN)
    if isinstance(value, list):
        return max((cells_in(part, name) for part in value), default=PLAIN)
    return cell_kind(value, formula=name == "formulaValue") if isinstance(value, str) else PLAIN


class Changes:
    """What a list of changes does, all together."""

    def __init__(self, tool, requests):
        self.kinds = KINDS[tool]
        # What the content can make Google do: see content.py.
        self.kind = PLAIN
        # The content comes from a place that the call does not name, or that is no file.
        self.from_elsewhere = False
        # A suggestion becomes text that the people who only view the file see too.
        self.accepts_suggestion = False
        # The answer tells what the comments of the file say.
        self.tells = False
        # Other files in Drive whose content goes into this one. Of those, the ones whose
        # text shows up here, and the ones of which only the title does. A sound and a
        # video have no words.
        self.sources = set()
        self.texts = set()
        self.titles = set()
        # The people who get an email with the text of the change.
        self.people = set()
        if not isinstance(requests, list):
            raise unknown(tool)
        for request in requests:
            if not isinstance(request, dict) or len(request) != 1:
                raise unknown(tool)
            ((kind, change),) = request.items()
            if kind not in self.kinds or not isinstance(change, dict):
                raise unknown(tool)
            self.add(kind, change)

    def add(self, kind, change):
        fields = set(keys_in(change))
        if kind in LOADING or fields & LOADING_FIELDS:
            self.kind = max(self.kind, LOADS)
        if kind in COPYING:
            self.source(change.get(COPYING[kind]), text=kind != "createAudio")
        if kind == "createVideo":
            if change.get("source") == "DRIVE":
                self.source(change.get("id"), text=False)
            elif change.get("source") == "YOUTUBE":
                self.kind = max(self.kind, LOADS)
            else:
                raise ValueError("a change names a video in a way this annotator does not know")
        if kind == "insertRichLink":
            self.rich_link(change)
        if kind in NOTIFYING:
            self.people |= addresses(change)
        self.from_elsewhere |= kind in FROM_ELSEWHERE
        if kind not in DATA_SOURCE_PLAIN and any(DATA_SOURCE in name.lower() for name in fields):
            self.from_elsewhere = True
        self.accepts_suggestion |= kind == "acceptSuggestion"
        self.tells |= kind in TELLING
        if self.kinds is SPREADSHEET_KINDS:
            if kind in REBUILDING or fields & SPREADSHEET_FIELDS:
                self.kind = READS
            self.kind = max(self.kind, cells_in(change), self.pasted(kind, change))

    @staticmethod
    def pasted(kind, change):
        if kind != "pasteData":
            return PLAIN
        if change.get("html") or not isinstance(change.get("data"), str):
            return READS
        return table_kind(change["data"], change.get("delimiter"))

    def source(self, file_id, text=True, title=False):
        if not isinstance(file_id, str) or not FILE_ID.fullmatch(file_id):
            raise ValueError("a change names a file in a way this annotator cannot read")
        self.sources.add(file_id)
        if title:
            self.titles.add(file_id)
        elif text:
            self.texts.add(file_id)

    def rich_link(self, change):
        """The link shows the title of what it points to: a file in Drive, or a page on the web."""
        about = change.get("richLinkProperties")
        address = about.get("uri") if isinstance(about, dict) else None
        file_id = drive_file(address) if isinstance(address, str) else None
        if file_id:
            self.source(file_id, title=True)
        else:
            self.kind = max(self.kind, LOADS)


def drive_file(address):
    """The file in Drive that an address of Google names, or None for an address of another site.
    An address of Google that names no file, or more than one, cannot be read here."""
    try:
        parts = urllib.parse.urlsplit(address.strip())
        host = (parts.hostname or "").rstrip(".").lower()
    except ValueError:
        raise ValueError("a change holds an address this annotator cannot read") from None
    if host != "google.com" and not host.endswith(".google.com"):
        return None
    query = urllib.parse.parse_qsl(parts.query, keep_blank_values=True)
    named = IN_PATH.findall(parts.path) + [value for name, value in query if name.lower() == "id"]
    if len(named) != 1:
        raise ValueError("a change holds an address of Google this annotator cannot read")
    return named[0]


def unknown(tool):
    return ValueError(f"{tool} holds a change of a kind this annotator does not know")
