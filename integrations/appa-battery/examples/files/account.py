"""Whose Files account the key opens, and which person that account is.

With many people, OpenAPPA names the person in `APPA_PRINCIPAL`, usually by a work address.
Their Files account can be a personal one, with another address. That is still the same
person: they connected it themselves. A company account with another address is a colleague's.
"""

import os

from consult import Api, CannotAnswer

PRINCIPAL_VARIABLE = "APPA_PRINCIPAL"


class OtherAccount(CannotAnswer):
    """The key works, and it opens the account of another person."""


class Account:
    def __init__(self):
        self.service = Api("APPA_PROVIDER_FILES_URL", "APPA_PROVIDER_FILES_TOKEN")
        me = self.service.get("/api/me")
        self.address = me["email"].lower()
        # One person: the account is all that says who they are.
        # The rules compare this name with the one OpenAPPA uses, so it stays as it is given.
        self.person = os.environ.get(PRINCIPAL_VARIABLE, "") or self.address
        # A kind that this script does not know counts as a company account.
        if self.person.lower() != self.address and me["kind"] != "personal":
            raise OtherAccount("the key opens the company account of another person")

    def reader(self, address):
        """One reader. The account's own address becomes the person, else they are a
        stranger in their own files."""
        address = address.lower()
        return self.person if address in (self.address, self.person.lower()) else address
