"""Who can open a Google Drive file, asked with the person's own sign-in or with
a service account that the file is shared with.

Drive shows a file's sharing to the people who may change it. Readers that it
will not list could be anyone for a write, and could be the person alone for a
read.
"""

from google_client import CLOSED, GoogleError, NotFound, each, paginated, quote
from workspace_directory import Once

DRIVE = "https://www.googleapis.com/drive/v3"
USERINFO = "https://openidconnect.googleapis.com/v1/userinfo"
DOCS = "https://docs.googleapis.com/v1/documents"
SOURCE = "google-workspace"
PERSONAL_DOMAINS = ("gmail.com", "googlemail.com")

SELF = "self"
COMPANY = "company"
PUBLIC = "public"
# From the fewest readers to the most.
CHAIN = [SELF, COMPANY, PUBLIC]

# The id that Drive accepts for the root of My Drive.
ROOT = "root"
# A folder that the check cannot see. Anyone could read it.
UNSEEN = object()
# Google's own formats, such as Docs and Sheets. A download exports them.
GOOGLE_FORMATS = "application/vnd.google-apps."
DOCUMENT = f"{GOOGLE_FORMATS}document"
SPREADSHEET = f"{GOOGLE_FORMATS}spreadsheet"
# The roles that can change the content of a file.
WRITERS = ("owner", "organizer", "fileOrganizer", "writer")
SHORTCUT = f"{GOOGLE_FORMATS}shortcut"
PERMISSION_FIELDS = "nextPageToken,permissions(type,role,emailAddress,domain,allowFileDiscovery,deleted,view)"
FILE_FIELDS = "mimeType,parents,owners(emailAddress),capabilities(canReadLabels,canComment),copyRequiresWriterPermission"
REVISION_FIELDS = "nextPageToken,revisions(lastModifyingUser(emailAddress,me))"


def widest(*levels):
    return max(levels, key=CHAIN.index)


class Person:
    """Whose Drive the scripts read. `email` is the name that a session knows
    them by; their Drive account can have another address."""

    def __init__(self, email, drive_email, domain):
        self.email = email
        self.drive_email = drive_email.lower()
        self.addresses = {email.lower(), self.drive_email}
        # The Workspace's domain. Empty for a personal account.
        self.domain = domain.lower()


def named_person(email):
    """A person that a service account checks files for as itself. Their address
    is all that it knows of them."""
    domain = email.rpartition("@")[2].lower()
    return Person(email, email, "" if domain in PERSONAL_DOMAINS else domain)


def signed_in_person(call, principal=None):
    """The person whose sign-in the scripts use. A host that serves many people
    names each of them in `principal`; the account itself says who one person is."""
    try:
        info = call(USERINFO)
    except GoogleError:
        # A sign-in for Drive alone does not open the profile.
        info = {}
    address = info.get("email")
    if address and not principal:
        email = address if info.get("email_verified") else f"{SOURCE}:{address}"
        return Person(email, address, info.get("hd") or "")
    drive_email = drive_address(call)
    if address and address.lower() == drive_email.lower():
        domain = info.get("hd") or ""
    else:
        # Without the profile, only these addresses are surely personal.
        domain = drive_email.rpartition("@")[2]
        domain = "" if domain.lower() in PERSONAL_DOMAINS else domain
    return Person(principal or drive_email, drive_email, domain)


def drive_address(call):
    address = (call(f"{DRIVE}/about", fields="user(emailAddress)").get("user") or {}).get("emailAddress")
    if not address:
        raise GoogleError("Drive does not say whose account it is")
    return address


class Drive:
    """Drive as one check sees it. Each file is looked up once.

    `keys` are the addresses of the service accounts that the checks use: a file
    is shared with one only to be checked, so it is no reader. `as_key` says that
    `call` asks as such an account, which sees less than the person does.
    Without `own`, the checks have no sign-in of the person, so nobody says that
    the Drive tools use the person's account and not one that others share.
    `as_owner` gives Drive as a colleague sees it, where a service account may
    act for the people of the company."""

    def __init__(self, call, person, directory, keys=(), as_key=False, own=True, as_owner=None):
        self.own = own
        self.as_owner = as_owner
        self._owner_call = Once(self._open_as_owner)
        self.call = call
        self.keys = keys
        self.as_key = as_key
        self.person = person
        self.directory = directory
        self._permissions = Once(self._list_permissions)
        self._file = Once(self._look_up_file)
        self._people = Once(self._list_people)
        self._revisers = Once(self._list_revisers)
        self._suggested = Once(self._look_for_suggestions)

    # --- levels ---

    def readers(self, file_id, beyond_view=False):
        """The narrowest level that holds everyone who can read a write's
        target. `beyond_view` leaves out those who can only view it."""
        if file_id is UNSEEN:
            return PUBLIC
        if file_id == ROOT:
            # Nobody can share the root of My Drive.
            return SELF if self.own else self._company_or_anyone()
        listed = self._permissions(file_id)
        if listed is None:
            return PUBLIC
        grants = [grant for grant in listed if not beyond_view or grant.get("role") != "reader"]
        if any(grant.get("type") == "anyone" for grant in grants):
            return PUBLIC
        return widest(SELF, *each(self._level, grants))

    def content_readers(self, file_id, comments=False, suggestions=False):
        """The widest level of which everyone can already open the content."""
        file, listed = self._file(file_id), self._permissions(file_id)
        # A shortcut has its own sharing, not that of the file it opens.
        if file is None or listed is None or file.get("mimeType") == SHORTCUT:
            return SELF
        unseen = self._roles_not_shown(file_id, file, comments, suggestions)
        # A published or metadata view does not read the content.
        grants = [grant for grant in listed if not grant.get("view") and grant.get("role") not in unseen]
        links = [grant for grant in grants if grant.get("type") == "anyone"]
        if any(grant.get("allowFileDiscovery") for grant in links):
            return PUBLIC
        # Only people who were given the link can open such a file.
        if any(self._is_company_domain(grant) for grant in grants) or (links and self.directory.known):
            return COMPANY
        return SELF

    def content(self, file_id, comments=False, suggestions=False):
        """Everyone who can already open what a read of the file returns: a
        level, or the file itself where its sharing list names them."""
        level = self.content_readers(file_id, comments, suggestions)
        file = self._file(file_id)
        # The list also counts viewers who are added later, and they do not see
        # all that such a read returns.
        if file is None or comments or file.get("copyRequiresWriterPermission"):
            return level
        named = self.named_readers(file_id)
        # So a suggestion counts here also while nobody can only view the document.
        if named is None or self._roles_not_shown(file_id, file, comments, suggestions, later=True):
            return level
        return named

    def named_readers(self, file_id):
        """`file/<id>`, or None where a level says it as well or nobody can."""
        # Whose My Drive the root is, only `readers` says.
        if file_id == ROOT or self.content_readers(file_id) == self.readers(file_id):
            return None
        return f"file/{file_id}" if self._people(file_id) else None

    def people(self, file_id):
        """Everyone who can open one file, for the audience that names them.

        Where Drive does not say, somebody else may open it too: only public data
        can then go into it. An error here would stop every later call of a
        session that read the file."""
        return self._people(file_id) or [self.person.email, f"{SOURCE}:unlisted-{file_id}"]

    def found(self, file_id):
        """Whether Drive shows the file to the person at all."""
        return self._file(file_id) is not None

    def is_shortcut(self, file_id):
        """Whether the file only opens another one, whose labels it does not have."""
        return (self._file(file_id) or {}).get("mimeType") == SHORTCUT

    # --- whose text ---

    def outsiders_text(self, file_id, comments=False, suggestions=False, cells=True, listed_only=False):
        """Whether somebody outside the company can have written what a read
        of the file returns. Such text can tell an agent what to do.

        The people who can change a file write its text, and so do those who
        can comment where the read returns comments or suggestions. Somebody
        who changed the file earlier wrote a part of it too. `cells` says that
        the cells of a spreadsheet count as such text: a form writes the
        answers of strangers into them, and a formula loads web pages, and
        Drive tells neither. With `listed_only`, the owner of a file does not
        stand for the people who can change it, where Drive does not list them."""
        file, listed = self._file(file_id), self._permissions(file_id)
        if file is None or file.get("mimeType") == SHORTCUT:
            return True
        if cells and file.get("mimeType") == SPREADSHEET:
            return True
        if listed is None:
            # Drive does not say who can change the file or who can comment on it. Its owner is
            # then the one who is known, and only for the text of the file. A person who can
            # comment sees the suggestions in a document, and nobody says who made them. Where
            # a service account asks as itself, Drive says what the key can do, not the person.
            sees = self.as_key or (file.get("capabilities") or {}).get("canComment")
            suggested = suggestions and file.get("mimeType") == DOCUMENT and sees and self._suggested(file_id)
            return bool(listed_only or comments or suggested or not self._owned_inside(file))
        authors = {role: [grant for grant in listed if grant.get("role") == role and not grant.get("view")] for role in (*WRITERS, "commenter")}
        writers = [grant for role in WRITERS for grant in authors[role]]
        if widest(SELF, *each(self._level, writers)) == PUBLIC:
            return True
        if widest(SELF, *each(self._level, authors["commenter"])) == PUBLIC:
            # The document is read for suggestions only where an outsider can have made one.
            if comments or (suggestions and file.get("mimeType") == DOCUMENT and self._suggested(file_id)):
                return True
        return self._outsider_saved(file_id)

    def outsiders_comment(self, file_id):
        """Whether somebody outside the company can comment on the file and cannot change it. Such a
        person can have made a suggestion, and wrote nothing else of the file."""
        listed = self._permissions(file_id)
        if listed is None:
            return True
        commenters = [grant for grant in listed if grant.get("role") == "commenter" and not grant.get("view")]
        return widest(SELF, *each(self._level, commenters)) == PUBLIC

    def _outsider_saved(self, file_id):
        """Whether somebody outside the company saved a version of the file.
        Also where Drive does not list the versions: nobody then says who did."""
        revisers = self._revisers(file_id)
        return revisers is None or any(self._level({"type": "user", **author}) == PUBLIC for author in revisers)

    def prepare(self, file_id, versions=False):
        """Asks Drive at once for what a check of one file needs."""
        each(lambda look: look(file_id), [self._file, self._permissions, *([self._revisers] if versions else [])])

    def _owned_inside(self, file):
        """True where each owner is the person or an active colleague. A file
        of a shared drive has no owner."""
        owners = [(owner.get("emailAddress") or "").lower() for owner in file.get("owners") or []]
        return bool(owners) and all(
            owner and (owner in self.person.addresses or self.directory.active_user(owner)) for owner in owners
        )

    def _list_revisers(self, file_id):
        """Who saved each version of the file, without the person. None where
        Drive does not list the versions."""
        url = f"{DRIVE}/files/{quote(file_id)}/revisions"
        try:
            listing = list(paginated(self.call, url, "revisions", pageSize=200, fields=REVISION_FIELDS))
        except CLOSED:
            try:
                # As the owner, `me` is the owner, who is a colleague.
                listing = list(paginated(self._owner_call(file_id), url, "revisions", pageSize=200, fields=REVISION_FIELDS))
            except CLOSED:
                return None
        return [author for author in (revision.get("lastModifyingUser") or {} for revision in listing) if not author.get("me")]

    def all_read(self, file_id, addresses):
        """Whether each of these addresses can open the file already."""
        people = self._people(file_id)
        return people is not None and {address.lower() for address in addresses} <= {name.lower() for name in people}

    def copies_formulas(self, file_id):
        """Whether a copy of the file can carry a formula that sends the cells
        of the copy to a website, also what is written there later.

        Only a spreadsheet calculates. Such a formula comes from somebody who
        can change the spreadsheet, or from an agent: content.py lets an agent
        write one only where anyone can find the file. So a spreadsheet has
        none if only the person and the company can change it, and not
        everyone can find it. The script reads no cell, so any other
        spreadsheet counts as one that has."""
        file, listed = self._file(file_id), self._permissions(file_id)
        # A shortcut opens another file, and Drive does not say which of the two a copy takes.
        if file is None or file.get("mimeType") == SHORTCUT:
            return True
        if file.get("mimeType") != SPREADSHEET:
            return False
        if listed is None or self.content_readers(file_id) == PUBLIC:
            return True
        writers = [grant for grant in listed if grant.get("role") in WRITERS]
        # Somebody who changed the spreadsheet earlier can have left a formula in it.
        return widest(SELF, *each(self._level, writers)) == PUBLIC or self._outsider_saved(file_id)

    def format(self, file_id):
        """The kind of the file, as Drive names it."""
        return (self._file(file_id) or {}).get("mimeType")

    def is_exported(self, file_id):
        """Whether a download converts the file, and so can add its comments."""
        return ((self._file(file_id) or {}).get("mimeType") or "").startswith(GOOGLE_FORMATS)

    # --- places ---

    def new_file(self, folder, private_by_default):
        """Everyone who can read a file that is made in a folder. A Workspace
        can open each new file to the whole company, and Drive's MCP server has
        no way to turn that off for one file."""
        level = self.readers(folder)
        if private_by_default or not self.person.domain:
            return level
        return widest(level, self._company_or_anyone())

    def copy(self, file_id, private_by_default):
        """Everyone who can read a copy for which the call names no folder."""
        level = self.new_file(self.copy_folder(file_id), private_by_default)
        # Tools of an account that others share may be unable to add to the
        # person's folder. The copy then lands in that account's root.
        return level if self.own else widest(level, self._company_or_anyone())

    def _company_or_anyone(self):
        """Readers of whom only their company is known."""
        return COMPANY if self.directory.known else PUBLIC

    def copy_folder(self, file_id):
        """Where a copy lands when the call names no folder. A folder that the
        person cannot add to puts it in their own root."""
        file = self._file(file_id) or {}
        if self.as_key or not self.own:
            # Google says what the key may do there, not what the tools may.
            return next(iter(file.get("parents") or []), UNSEEN)
        for parent in (file.get("parents") or [])[:1]:
            try:
                folder = self.call(f"{DRIVE}/files/{quote(parent)}", supportsAllDrives="true", fields="capabilities(canAddChildren)")
            except CLOSED:
                return ROOT
            if (folder.get("capabilities") or {}).get("canAddChildren"):
                return parent
        return ROOT

    def inherited(self, file_id):
        """The readers that a folder gains when it takes its parent's sharing
        again. A parent that the person cannot see could be open to anyone."""
        parents = (self._file(file_id) or {}).get("parents")
        return widest(*map(self.readers, parents)) if parents else PUBLIC

    # --- sensitivity labels ---

    def labels(self, file_id):
        """The labels on a file, each with its choices, or None where Drive
        does not show them."""
        file = self._file(file_id)
        if not file or not (file.get("capabilities") or {}).get("canReadLabels"):
            return None
        found = set()
        try:
            for label in paginated(self.call, f"{DRIVE}/files/{quote(file_id)}/listLabels", "labels", maxResults=100):
                found.add(label["id"])
                for field in (label.get("fields") or {}).values():
                    found.update(f"{label['id']}/{choice}" for choice in field.get("selection") or [])
        except CLOSED:
            return None
        return found

    def owned_outside(self, file_id):
        """True where another company owns the file, so it has that company's labels."""
        owners = [owner.get("emailAddress") for owner in (self._file(file_id) or {}).get("owners") or []]
        return bool(owners) and all(
            owner and owner.rpartition("@")[2].lower() != self.person.domain and not self.directory.is_account(owner)
            for owner in owners
        )

    # --- what Drive says, each asked once ---

    def _list_permissions(self, file_id):
        """Every live permission, published views included. None where Drive
        does not list them for this person, nor for the owner of the file."""
        for call in (self.call, lambda *path, **query: self._owner_call(file_id)(*path, **query)):
            try:
                listing = paginated(
                    call,
                    f"{DRIVE}/files/{quote(file_id)}/permissions",
                    "permissions",
                    supportsAllDrives="true",
                    includePermissionsForView="published",
                    pageSize=100,
                    fields=PERMISSION_FIELDS,
                )
                # A deleted account reads nothing.
                grants = [grant for grant in listing if not grant.get("deleted")]
                people = [grant for grant in grants if (grant.get("emailAddress") or "").lower() not in self.keys]
                # Somebody always reads a file. An empty list does not say who, also
                # for a file of the key's own.
                return people or None
            except CLOSED:
                # Another error says nothing about who can open the file, so the check then fails.
                continue
        return None

    def _open_as_owner(self, file_id):
        """Drive as the owner of the file sees it. Google shows who can open a
        file only to the people who can change it, so a file that the person
        can only view has no list for them. Where the service account may act
        for the company's people, it asks as the owner, if the owner is a
        colleague. It asks who can open the file, who saved its versions, and
        whether a document has open suggestions."""

        def closed(*_path, **_query):
            raise NotFound("nobody can list this for the person")

        owners = [(owner.get("emailAddress") or "").lower() for owner in (self._file(file_id) or {}).get("owners") or []]
        colleague = self.directory.active_user(owners[0]) if self.as_owner and owners else None
        if not colleague or colleague.lower() in self.person.addresses:
            return closed
        return self.as_owner(colleague) or closed

    def _look_up_file(self, file_id):
        try:
            return self.call(f"{DRIVE}/files/{quote(file_id)}", supportsAllDrives="true", fields=FILE_FIELDS)
        except CLOSED:
            return None

    def _is_company_domain(self, grant):
        return (
            grant.get("type") == "domain"
            and bool(self.person.domain)
            and (grant.get("domain") or "").lower() == self.person.domain
            and self.directory.known
        )

    def _level(self, grant):
        """The narrowest level that holds everyone one permission lets in."""
        address = (grant.get("emailAddress") or "").lower()
        kind = grant.get("type")
        if self._is_company_domain(grant):
            return COMPANY
        if kind == "user" and address:
            if address in self.person.addresses:
                return SELF
            if self.directory.active_user(address):
                return COMPANY
        if kind == "group" and address and self.directory.active_members(address):
            return COMPANY
        return PUBLIC

    def _list_people(self, file_id):
        file, listed = self._file(file_id), self._permissions(file_id)
        if (
            file is None
            or listed is None
            or file.get("mimeType") == SHORTCUT
            # Its owner lets only editors pass the content on.
            or file.get("copyRequiresWriterPermission")
            # A published copy has readers of its own.
            or any(grant.get("view") for grant in listed)
        ):
            return None
        found = {self.person.email}
        for readers in each(lambda grant: self._readers(grant, file_id), listed):
            if readers is None:
                return None
            found.update(readers)
        return sorted(found)

    def _readers(self, grant, file_id):
        """The readers that one permission adds, or None where it does not say.

        A group, a domain or a link outside the Workspace counts as one reader:
        who is behind it is unknown, but it is the same people each time."""
        kind = grant.get("type")
        address = (grant.get("emailAddress") or "").lower()
        if kind == "anyone":
            if grant.get("allowFileDiscovery"):
                return None
            return [f"{SOURCE}:link-{file_id}", *self.directory.everyone()]
        if kind == "domain":
            if self._is_company_domain(grant):
                return self.directory.everyone()
            domain = (grant.get("domain") or "").lower()
            return [f"{SOURCE}:domain-{domain}"] if domain else None
        if kind == "user" and address:
            if address in self.person.addresses:
                return [self.person.email]
            return [self.directory.active_user(address) or address]
        if kind == "group" and address:
            return self.directory.active_members(address) or [f"{SOURCE}:group-{address}"]
        return None

    def _roles_not_shown(self, file_id, file, comments, suggestions, later=False):
        """The roles that do not see all that a read of the file returns.
        `later` also counts the people who can be given such a role afterwards."""
        if file.get("copyRequiresWriterPermission"):
            # Only editors may pass the content on.
            return ("reader", "commenter")
        if comments:
            return ("reader",)
        # Only where somebody can only view the document does a suggestion change who sees all.
        viewers = later or any(grant.get("role") == "reader" for grant in self._permissions(file_id) or [])
        if suggestions and viewers and file.get("mimeType") == DOCUMENT and self._suggested(file_id):
            return ("reader",)
        return ()

    def _look_for_suggestions(self, file_id):
        """Whether a Google Doc has pending suggestions, which its viewers do
        not see. True where Google does not say."""
        for call in (lambda: self.call, lambda: self._owner_call(file_id)):
            try:
                document = call()(f"{DOCS}/{quote(file_id)}", suggestionsViewMode="SUGGESTIONS_INLINE", includeTabsContent="true")
            except GoogleError:
                # Google shows suggestions only to the people who can comment. The owner can.
                continue
            return holds_suggestion(document)
        return True


def holds_suggestion(document):
    """Every kind of suggestion sits under a `suggested...` name."""
    waiting = [document]
    while waiting:
        value = waiting.pop()
        if isinstance(value, dict):
            if any(name.startswith("suggested") and inner for name, inner in value.items()):
                return True
            waiting.extend(value.values())
        elif isinstance(value, list):
            waiting.extend(value)
    return False
