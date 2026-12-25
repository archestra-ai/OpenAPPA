"""Which Google credentials a script uses, and for whom.

  APPA_PROVIDER_GOOGLE_WORKSPACE_DIRECTORY  one key for everyone. A service
                                            account checks everyone's files.
                                            Where the key can, it reads a
                                            company's Directory
  APPA_PROVIDER_GOOGLE_WORKSPACE_TOKEN      the person's own Google sign-in. It
                                            checks files only without a service
                                            account. With one, it only says
                                            which Google account is theirs
  APPA_PRINCIPAL                            the person that a session acts for,
                                            on a host that serves many people
"""

from drive_sharing import Drive, named_person, signed_in_person
from google_client import MissingCredential, SignInRefused, access_token, rest_api, service_account, timeout_seconds
from saved_sign_in import local_sign_in
from workspace_directory import SCOPES as DIRECTORY_SCOPES
from workspace_directory import Directory

TOKEN_VAR = "APPA_PROVIDER_GOOGLE_WORKSPACE_TOKEN"
DIRECTORY_VAR = "APPA_PROVIDER_GOOGLE_WORKSPACE_DIRECTORY"
PRINCIPAL_VAR = "APPA_PRINCIPAL"
DRIVE_SCOPES = ["https://www.googleapis.com/auth/drive.readonly"]


class Connections:
    """The Google APIs for one consult, each signed in to when it is needed.
    `shared` is a host that serves many people: it names each of them, and a
    sign-in saved on that computer is never used.

    A service account asks Google as the person where it may: as the account
    that they signed in with, or else as the address that the host knows them
    by. Google refuses that for a personal account and for another company's.
    The service account then asks as itself, and sees only what is shared with
    its own address."""

    def __init__(self, environ, shared=False, connect=rest_api):
        self.shared = shared
        self.connect = connect
        self.timeout = timeout_seconds(environ)
        self.principal = environ.get(PRINCIPAL_VAR) or None
        self.shared_key = environ.get(DIRECTORY_VAR) or None
        self.sign_in = environ.get(TOKEN_VAR) or (None if shared else local_sign_in(environ))
        self.own = bool(self.sign_in)
        self.credential = self.shared_key if service_account(self.shared_key) else self.sign_in
        # The address of a service account that asks as itself.
        self.asks_as = None
        # Whose sign-in it is, where a service account checks the files.
        self.account = None
        self._person_call = None

    def person_call(self):
        """Google's APIs as the person."""
        if self.shared and not self.principal:
            raise MissingCredential("the session names no person")
        if not self.credential:
            raise MissingCredential("no Google login is set. Run sign_in.py")
        if self._person_call is None:
            self._person_call = self._open_drive()
        return self._person_call

    def _open_drive(self):
        key = service_account(self.credential)
        if not key:
            return self._open(self.credential, DRIVE_SCOPES)
        self.account = self._signed_in_account()
        if not self.account:
            self.principal = self.principal or key.get("subject")
            if not self.principal:
                raise MissingCredential("the service account key names no person. Add their address to its JSON as `subject`")
        try:
            return self._open(self.credential, DRIVE_SCOPES, self.account.drive_email if self.account else self.principal)
        except SignInRefused:
            call = self._open(self.credential, DRIVE_SCOPES)
            self.asks_as = key["client_email"]
            return call

    def _signed_in_account(self):
        """The person as their own sign-in names them, or None without one that
        works. The Drive tools use the same sign-in, so they cannot reach
        another account while Google refuses it. A service account key in its
        place names no person."""
        if self.sign_in and not service_account(self.sign_in):
            try:
                return signed_in_person(self._open(self.sign_in, DRIVE_SCOPES), self.principal)
            except SignInRefused:
                self.own = False
        return None

    def key_call(self):
        """Drive as the shared service account itself."""
        return self._open(self.shared_key, DRIVE_SCOPES)

    def person(self):
        """Whose files the checks are about."""
        call = self.person_call()
        if self.account:
            return self.account
        return named_person(self.principal) if self.asks_as else signed_in_person(call, self.principal)

    def directory_call(self):
        """The company's Directory, or None where nothing can open one."""
        if self.shared_key:
            key = service_account(self.shared_key)
            if key and not key.get("subject"):
                # Only an administrator reads a Directory, and the key names none.
                return None
            return self._open(self.shared_key, DIRECTORY_SCOPES, key and key["subject"])
        if self.shared:
            return None
        # One person's own sign-in may also open their company's Directory.
        call = self.person_call()
        return None if self.asks_as else call

    def drive(self):
        person = self.person()
        # A personal account belongs to no Workspace.
        directory = Directory(self.directory_call() if person.domain or self.shared_key else None)
        keys = map(service_account, (self.credential, self.shared_key))
        addresses = {key["client_email"].lower() for key in keys if key}
        # Only a service account that acts for the company's people can ask as one of them.
        as_owner = self.colleague_call if service_account(self.credential) and not self.asks_as else None
        return Drive(self.person_call(), person, directory, addresses, bool(self.asks_as), self.own, as_owner)

    def colleague_call(self, address):
        """Drive as one colleague, or None where Google does not let the key act for them."""
        try:
            return self._open(self.credential, DRIVE_SCOPES, address)
        except SignInRefused:
            return None

    def _open(self, credential, scopes, principal=None):
        return self.connect(access_token(credential, scopes, principal, self.timeout), self.timeout)
