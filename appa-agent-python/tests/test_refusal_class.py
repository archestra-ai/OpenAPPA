import subprocess
import sys
from pathlib import Path

import pytest
from appa_agent_python import AppaError, Session


def test_a_runtime_refusal_raises_with_its_class(session: Session) -> None:
    with pytest.raises(AppaError) as raised:
        session.check("never_declared", {})
    assert (raised.value.refusal_class, raised.value.retry) == ("undeclared_tool", None)


def test_a_session_fault_raises_without_a_class(session: Session) -> None:
    with pytest.raises(AppaError) as raised:
        session.report("nothing was proposed")
    assert (raised.value.refusal_class, raised.value.retry) == (None, None)


# `AppaError.__setattr__` runs while the refusal is being raised, so another
# thread's use of the session there finds the lock still held, or free.
USE_SESSION_WHILE_RAISING = """
import json
from concurrent.futures import ThreadPoolExecutor

from appa_agent_python import AppaError, Session
from conftest import PLAIN_POLICY

session = Session(PLAIN_POLICY, json.dumps(["delegate", "read_ticket", "deliver_result"]), "task")
pool = ThreadPoolExecutor(max_workers=1)
concurrent = []
set_attribute = AppaError.__setattr__


def use_session_then_set(error, name, value):
    if name == "refusal_class":
        concurrent.append(pool.submit(session.child, "missing").exception())
    set_attribute(error, name, value)


AppaError.__setattr__ = use_session_then_set
try:
    session.check("never_declared", {})
except AppaError as refusal:
    assert (refusal.refusal_class, refusal.retry) == ("undeclared_tool", None)
else:
    raise AssertionError("the undeclared tool was not refused")
assert [type(error) for error in concurrent] == [AppaError], concurrent
"""


def test_raising_a_refusal_leaves_the_session_usable_from_another_thread() -> None:
    # A deadlock holds the GIL, so only a separate process can time out on it.
    subprocess.run(
        [sys.executable, "-c", USE_SESSION_WHILE_RAISING],
        cwd=Path(__file__).parent,
        timeout=30,
        check=True,
    )
