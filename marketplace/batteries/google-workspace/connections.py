"""Which Google credentials a script uses, and for whom.

  APPA_PROVIDER_GOOGLE_WORKSPACE_TOKEN      the person's own Google sign-in, or
                                            a company's key that acts as them
  APPA_PROVIDER_GOOGLE_WORKSPACE_DIRECTORY  optional: a company's key that
                                            reads its Workspace Directory
  APPA_PRINCIPAL                            the person that a session acts for,
                                            on a host that serves many people
"""

from drive_sharing import Drive, signed_in_person
from google_client import MissingCredential, access_token, rest_api, timeout_seconds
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
    sign-in saved on that computer is never used."""

    def __init__(self, environ, shared=False, connect=rest_api):
        self.shared = shared
        self.connect = connect
        self.timeout = timeout_seconds(environ)
        self.principal = environ.get(PRINCIPAL_VAR) or None
        self.company_key = environ.get(DIRECTORY_VAR) or None
        self.credential = environ.get(TOKEN_VAR) or (None if shared else local_sign_in(environ))
        self._person_call = None

    def person_call(self):
        """Google's APIs as the person."""
        if self.shared and not self.principal:
            raise MissingCredential("the session names no person")
        if not self.credential:
            raise MissingCredential("nobody signed in to Google for this check. Run sign_in.py")
        if self._person_call is None:
            self._person_call = self._open(self.credential, DRIVE_SCOPES, self.principal)
        return self._person_call

    def directory_call(self):
        """The company's Directory, or None where nothing can open one."""
        if self.company_key:
            return self._open(self.company_key, DIRECTORY_SCOPES, None)
        # One person's own sign-in may also open their company's Directory.
        return None if self.shared else self.person_call()

    def drive(self):
        call = self.person_call()
        person = signed_in_person(call, self.principal)
        # A personal account belongs to no Workspace.
        directory = Directory(self.directory_call() if person.domain or self.company_key else None)
        return Drive(call, person, directory)

    def _open(self, credential, scopes, principal):
        return self.connect(access_token(credential, scopes, principal, self.timeout), self.timeout)
