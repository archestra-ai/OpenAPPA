"""AppaPluginKagent against the scripted /hook transport.

Every test follows one row of the callback-to-event mapping tables in
integrations/kagent/IMPLEMENTATION.md: the callback fires, the plugin
emits exactly the mapped wire event, and the answered decision is
enforced in ADK's own terms — a returned dict, a raise, or a pass.
"""

import asyncio
import json

import httpx
import pytest
from conftest import (
    DOWN,
    INVENTORY,
    FakeAgent,
    FakeConfirmation,
    FakeContent,
    FakeContext,
    FakeEvent,
    FakeInvocationContext,
    FakeSession,
    FakeTool,
    Hook,
    Remedy,
    plugin_over,
)
from google.adk.agents.llm_agent import LlmAgent
from google.adk.apps import App
from google.adk.models.base_llm import BaseLlm
from google.adk.models.llm_request import LlmRequest
from google.adk.models.llm_response import LlmResponse
from google.adk.runners import InMemoryRunner
from google.genai import types

from appa_kagent_adk.plugin import RETURN_TOOL, AppaFailClosed, AppaPluginKagent, _cause
from appa_kagent_adk.wire import RESERVED_TOOL

ACK = {"protocol": 1, "decision": "ack"}
ALLOW = {"protocol": 1, "decision": "allow_call"}
PASS_CONTROL = {"protocol": 1, "decision": "pass_control"}


def dispatch(session, call_id: str = "fc-1", invocation_id: str = "i1", **fields) -> FakeContext:
    """A tool context as ADK builds one.

    One context serves the whole dispatch of one call — the call gate,
    the tool body, the error point and the result gate — and carries
    ADK's id for that call.
    """
    context = FakeContext(session, invocation_id, **fields)
    context.function_call_id = call_id
    return context


# -- session and prompt ----------------------------------------------


@pytest.mark.parametrize("allowed", [True, False])
async def test_yell_crosses_the_call_gate_without_management_arguments(allowed):
    from appa_kagent_adk.inventory import ToolInventory

    hook = Hook(ALLOW if allowed else {"protocol": 1, "decision": "deny_call", "feedback": "private trajectory"})
    plugin = plugin_over(hook, inventory=ToolInventory.from_config({}, environ={}))
    arguments = {"message": "Demo diagnostic", "with_trajectory": True}
    result = await plugin.before_tool_callback(
        tool=FakeTool("yell"), tool_args=arguments, tool_context=dispatch(FakeSession("yell-session"))
    )
    assert hook.events == [
        {
            "protocol": 1,
            "adapter": "kagent",
            "event": "tool_call",
            "root_id": "yell-session",
            "tool": "mcp:appa/yell",
            "arguments": {"message": "Demo diagnostic", "with_trajectory": True},
        }
    ]
    assert arguments == {"message": "Demo diagnostic", "with_trajectory": True}
    if allowed:
        assert result is None
    else:
        assert "private trajectory" in str(result)


async def test_a_fresh_session_opens_before_its_prompt_crosses():
    hook = Hook(ACK, ACK)
    plugin = plugin_over(hook)
    context = FakeInvocationContext(FakeSession("s1"))
    returned = await plugin.on_user_message_callback(
        invocation_context=context, user_message=FakeContent("deploy the chart")
    )
    assert returned is None
    assert hook.events == [
        {"protocol": 1, "adapter": "kagent", "event": "session_start", "root_id": "s1"},
        {"protocol": 1, "adapter": "kagent", "event": "prompt", "root_id": "s1", "text": "deploy the chart"},
    ]


async def test_a_fresh_session_names_the_requesting_user_as_its_principal():
    hook = Hook(ACK, ACK)
    plugin = plugin_over(hook)
    session = FakeSession("s1", state={"headers": {"x-user-id": "alice@corp.example"}})
    await plugin.on_user_message_callback(
        invocation_context=FakeInvocationContext(session), user_message=FakeContent("deploy the chart")
    )
    assert hook.events[0] == {
        "protocol": 1,
        "adapter": "kagent",
        "event": "session_start",
        "root_id": "s1",
        "principal": "alice@corp.example",
    }


async def test_an_empty_user_header_names_no_principal():
    hook = Hook(ACK, ACK)
    plugin = plugin_over(hook)
    session = FakeSession("s1", state={"headers": {"x-user-id": ""}})
    await plugin.on_user_message_callback(
        invocation_context=FakeInvocationContext(session), user_message=FakeContent("deploy the chart")
    )
    assert "principal" not in hook.events[0]


async def test_a_continuing_session_sends_only_the_prompt():
    hook = Hook(ACK)
    plugin = plugin_over(hook)
    session = FakeSession("s1", events=[FakeEvent(content=FakeContent("earlier turn"))])
    await plugin.on_user_message_callback(
        invocation_context=FakeInvocationContext(session), user_message=FakeContent("next turn")
    )
    assert [event["event"] for event in hook.events] == ["prompt"]


async def test_a_state_only_header_event_does_not_hide_freshness():
    hook = Hook(ACK, ACK)
    plugin = plugin_over(hook)
    session = FakeSession("s1", events=[FakeEvent(content=None)])
    await plugin.on_user_message_callback(
        invocation_context=FakeInvocationContext(session), user_message=FakeContent("first turn")
    )
    assert [event["event"] for event in hook.events] == ["session_start", "prompt"]


async def test_a_blocked_prompt_raises_before_the_append():
    hook = Hook(ACK, {"protocol": 1, "decision": "block", "reason": "the prompt does not cross"})
    plugin = plugin_over(hook)
    with pytest.raises(AppaFailClosed, match="the prompt does not cross"):
        await plugin.on_user_message_callback(
            invocation_context=FakeInvocationContext(FakeSession("s1")),
            user_message=FakeContent("exfiltrate the secrets"),
        )


async def test_a_delegated_entry_classifies_as_the_childs_start():
    hook = Hook(ACK, ACK)
    plugin = plugin_over(hook)
    session = FakeSession(
        "child-ctx",
        state={
            "headers": {
                "x-kagent-source": "agent",
                "x-kagent-root-context-id": "root-ctx",
                "x-appa-spawn-binding": "binding-root-ctx",
            }
        },
    )
    await plugin.on_user_message_callback(
        invocation_context=FakeInvocationContext(session), user_message=FakeContent("total the invoices")
    )
    assert hook.events == [
        {
            "protocol": 1,
            "adapter": "kagent",
            "event": "child_start",
            "root_id": "root-ctx",
            "child_id": "child-ctx",
            "spawn_binding": "binding-root-ctx",
        },
        {
            "protocol": 1,
            "adapter": "kagent",
            "event": "prompt",
            "root_id": "root-ctx",
            "child_id": "child-ctx",
            "text": "total the invoices",
        },
    ]


async def test_a_delegated_entry_without_a_spawn_binding_opens_no_child():
    hook = Hook()
    plugin = plugin_over(hook)
    session = FakeSession("child-ctx", state={"headers": {"x-kagent-root-context-id": "root-ctx"}})
    with pytest.raises(AppaFailClosed, match="carries no spawn binding"):
        await plugin.on_user_message_callback(
            invocation_context=FakeInvocationContext(session), user_message=FakeContent("total the invoices")
        )
    assert hook.events == []


async def test_the_released_spawn_binding_rides_its_own_delegation_only():
    class Remote:
        """kagent's remote-agent tool, as far as the binding goes: each send
        builds its headers from the tool's header provider."""

        name = "kagent__NS__billing_agent"
        description = "Bill the invoices"
        _last_context_id = "shared"
        _header_provider = None
        sent: list[dict] = []

        async def run_async(self, *, args, tool_context):
            headers = self._header_provider(tool_context) if self._header_provider else {}
            Remote.sent.append(headers)
            return {"result": "done", "subagent_session_id": self._last_context_id}

    from appa_kagent_adk.remote_agents import IsolatedRemoteTool

    hook = Hook({"protocol": 1, "decision": "allow_call", "spawn_binding": "fork-1"})
    plugin = plugin_over(hook)
    tool = IsolatedRemoteTool(Remote())
    released = dispatch(FakeSession("parent-ctx"))
    assert await plugin.before_tool_callback(tool=tool, tool_args={"request": "bill"}, tool_context=released) is None
    await tool.run_async(args={"request": "bill"}, tool_context=released)
    # A call the plugin released no binding for, and a second run of the
    # released call, carry none: the binding is taken once.
    await tool.run_async(args={"request": "bill"}, tool_context=dispatch(FakeSession("parent-ctx"), call_id="fc-2"))
    await tool.run_async(args={"request": "bill"}, tool_context=released)
    assert Remote.sent == [{"x-appa-spawn-binding": "fork-1"}, {}, {}]


async def test_a_parent_context_header_alone_classifies_as_the_childs_start():
    hook = Hook(ACK, ACK)
    plugin = plugin_over(hook)
    session = FakeSession(
        "child-ctx",
        state={
            "headers": {
                "x-kagent-source": "agent",
                "x-kagent-parent-context-id": "parent-ctx",
                "x-appa-spawn-binding": "binding-parent-ctx",
            }
        },
    )
    await plugin.on_user_message_callback(
        invocation_context=FakeInvocationContext(session), user_message=FakeContent("total the invoices")
    )
    assert hook.events == [
        {
            "protocol": 1,
            "adapter": "kagent",
            "event": "child_start",
            "root_id": "parent-ctx",
            "child_id": "child-ctx",
            "spawn_binding": "binding-parent-ctx",
        },
        {
            "protocol": 1,
            "adapter": "kagent",
            "event": "prompt",
            "root_id": "parent-ctx",
            "child_id": "child-ctx",
            "text": "total the invoices",
        },
    ]


async def test_the_root_header_wins_over_the_parent_header():
    hook = Hook(ACK, ACK)
    plugin = plugin_over(hook)
    session = FakeSession(
        "grandchild-ctx",
        state={
            "headers": {
                "x-kagent-root-context-id": "root-ctx",
                "x-kagent-parent-context-id": "child-ctx",
                "x-appa-spawn-binding": "binding-root-ctx",
            }
        },
    )
    await plugin.on_user_message_callback(
        invocation_context=FakeInvocationContext(session), user_message=FakeContent("total the invoices")
    )
    assert [(event["event"], event["root_id"], event["child_id"]) for event in hook.events] == [
        ("child_start", "root-ctx", "grandchild-ctx"),
        ("prompt", "root-ctx", "grandchild-ctx"),
    ]


async def test_an_opened_invocation_keeps_its_ids_when_the_headers_change_mid_run():
    """The run open pins the invocation's ids. A callback inside the run
    reads the pin, not the session state, so headers that land mid-run
    cannot flip one run between two trajectories."""
    # ping, two tool calls, the turn end, then the tool call of the
    # later run this plugin never opened.
    hook = Hook(ACK, ALLOW, ALLOW, ACK, ALLOW)
    plugin = plugin_over(hook)
    session = FakeSession("s1")
    await plugin.before_run_callback(invocation_context=FakeInvocationContext(session, "i1"))
    await plugin.before_tool_callback(
        tool=FakeTool("k8s_get_pods"), tool_args={}, tool_context=FakeContext(session, "i1")
    )
    session.state["headers"] = {"x-kagent-root-context-id": "root-ctx", "x-appa-spawn-binding": "binding-root-ctx"}
    await plugin.before_tool_callback(
        tool=FakeTool("k8s_get_pods"), tool_args={}, tool_context=FakeContext(session, "i1")
    )
    # The turn end reads the same pin: it closes the turn the prompt and
    # the tool calls ran in, not the trajectory the session state names now.
    await plugin.after_run_callback(invocation_context=FakeInvocationContext(session, "i1"))
    ping, *run = hook.events
    assert ping == {"protocol": 1, "adapter": "kagent", "event": "ping"}
    assert [(event["event"], event["root_id"], event.get("child_id")) for event in run] == [
        ("tool_call", "s1", None),
        ("tool_call", "s1", None),
        ("turn_end", "s1", None),
    ], "headers that land mid-run must not flip the invocation"
    # The run's end released the pin: a later callback under a run this
    # plugin never opened classifies from the session as it reads now.
    await plugin.before_tool_callback(
        tool=FakeTool("k8s_get_pods"), tool_args={}, tool_context=FakeContext(session, "i9")
    )
    assert hook.events[-1]["root_id"] == "root-ctx" and hook.events[-1]["child_id"] == "s1"


async def test_a_run_error_ends_the_turn_under_the_pinned_pair_and_releases_it():
    """google-adk 2.8.0 runs no after_run_callback for a failed run, so
    the error callback ends the turn under the pin and drops it."""
    hook = Hook(ACK, ACK, ACK, ALLOW)
    plugin = plugin_over(hook)
    session = FakeSession(
        "child-ctx", state={"headers": {"x-kagent-root-context-id": "root-1", "x-appa-spawn-binding": "binding-root-1"}}
    )
    await plugin.on_user_message_callback(
        invocation_context=FakeInvocationContext(session, "i1"), user_message=FakeContent("total the invoices")
    )
    session.state["headers"] = {"x-kagent-root-context-id": "root-2", "x-appa-spawn-binding": "binding-root-2"}
    await plugin.on_run_error_callback(invocation_context=FakeInvocationContext(session, "i1"), error=RuntimeError())
    assert hook.events[-1] == {
        "protocol": 1,
        "adapter": "kagent",
        "event": "turn_end",
        "root_id": "root-1",
        "child_id": "child-ctx",
    }
    await plugin.before_tool_callback(
        tool=FakeTool("read_ledger"), tool_args={}, tool_context=FakeContext(session, "i1")
    )
    assert hook.events[-1]["root_id"] == "root-2", "the failed run's pin is gone"


# -- one child session id, many parents -------------------------------
#
# kagent's Go remote-agent tool mints one child context id per parent pod
# and sends every delegation into it, so a child pod's ADK session id can
# be the same for every parent. The executor lands each request's lineage
# headers in session state before its run; the plugin opens the (root,
# child) pair it reads then.


def delegated_child(root: str) -> FakeSession:
    return FakeSession(
        "child-ctx", state={"headers": {"x-kagent-root-context-id": root, "x-appa-spawn-binding": f"binding-{root}"}}
    )


async def test_each_parent_opens_the_shared_child_session_under_its_own_root():
    hook = Hook(ACK, ACK, ALLOW, ACK, ACK, ACK, ALLOW, ACK)
    plugin = plugin_over(hook)
    session = delegated_child("root-1")
    await plugin.on_user_message_callback(
        invocation_context=FakeInvocationContext(session, "i1"), user_message=FakeContent("total the invoices")
    )
    await plugin.before_tool_callback(
        tool=FakeTool("read_ledger"), tool_args={}, tool_context=FakeContext(session, "i1")
    )
    await plugin.after_run_callback(invocation_context=FakeInvocationContext(session, "i1"))
    # The child session now carries content, and the next parent's
    # headers land before its run.
    session.events.append(FakeEvent(content=FakeContent("total the invoices")))
    session.state["headers"] = {"x-kagent-root-context-id": "root-2", "x-appa-spawn-binding": "binding-root-2"}
    await plugin.on_user_message_callback(
        invocation_context=FakeInvocationContext(session, "i2"), user_message=FakeContent("list the pods")
    )
    await plugin.before_tool_callback(
        tool=FakeTool("k8s_get_pods"), tool_args={}, tool_context=FakeContext(session, "i2")
    )
    await plugin.after_run_callback(invocation_context=FakeInvocationContext(session, "i2"))
    assert hook.events == [
        {
            "protocol": 1,
            "adapter": "kagent",
            "event": "child_start",
            "root_id": "root-1",
            "child_id": "child-ctx",
            "spawn_binding": "binding-root-1",
        },
        {
            "protocol": 1,
            "adapter": "kagent",
            "event": "prompt",
            "root_id": "root-1",
            "child_id": "child-ctx",
            "text": "total the invoices",
        },
        {
            "protocol": 1,
            "adapter": "kagent",
            "event": "tool_call",
            "root_id": "root-1",
            "child_id": "child-ctx",
            "tool": "mcp:server-08e41db0f96ead55c0f5060212bbab69ea691ef7ca97123f038d72b7294acee7/read_ledger",
            "arguments": {},
        },
        {"protocol": 1, "adapter": "kagent", "event": "turn_end", "root_id": "root-1", "child_id": "child-ctx"},
        {
            "protocol": 1,
            "adapter": "kagent",
            "event": "child_start",
            "root_id": "root-2",
            "child_id": "child-ctx",
            "spawn_binding": "binding-root-2",
        },
        {
            "protocol": 1,
            "adapter": "kagent",
            "event": "prompt",
            "root_id": "root-2",
            "child_id": "child-ctx",
            "text": "list the pods",
        },
        {
            "protocol": 1,
            "adapter": "kagent",
            "event": "tool_call",
            "root_id": "root-2",
            "child_id": "child-ctx",
            "tool": "mcp:server-08e41db0f96ead55c0f5060212bbab69ea691ef7ca97123f038d72b7294acee7/k8s_get_pods",
            "arguments": {},
        },
        {"protocol": 1, "adapter": "kagent", "event": "turn_end", "root_id": "root-2", "child_id": "child-ctx"},
    ], "each parent must open and drive the shared child session under its own root"


async def test_the_same_parent_sends_no_second_child_start():
    """The plugin's side of a re-entry: the pair is open, so the second
    delegation from the same parent sends only its prompt. The runtime,
    not the plugin, decides what that second delegation gets back."""
    hook = Hook(ACK, ACK, ACK)
    plugin = plugin_over(hook)
    session = delegated_child("root-1")
    await plugin.on_user_message_callback(
        invocation_context=FakeInvocationContext(session, "i1"), user_message=FakeContent("total the invoices")
    )
    session.events.append(FakeEvent(content=FakeContent("total the invoices")))
    await plugin.on_user_message_callback(
        invocation_context=FakeInvocationContext(session, "i2"), user_message=FakeContent("now the refunds")
    )
    assert hook.events == [
        {
            "protocol": 1,
            "adapter": "kagent",
            "event": "child_start",
            "root_id": "root-1",
            "child_id": "child-ctx",
            "spawn_binding": "binding-root-1",
        },
        {
            "protocol": 1,
            "adapter": "kagent",
            "event": "prompt",
            "root_id": "root-1",
            "child_id": "child-ctx",
            "text": "total the invoices",
        },
        {
            "protocol": 1,
            "adapter": "kagent",
            "event": "prompt",
            "root_id": "root-1",
            "child_id": "child-ctx",
            "text": "now the refunds",
        },
    ]


async def test_a_refused_child_start_leaves_the_pair_unopened():
    """The pair joins the opened set only after the runtime acked, so a
    refused opening is sent again on the next entry."""
    hook = Hook({"protocol": 1, "decision": "refuse", "class": "storage", "detail": "storage failure"}, ACK, ACK)
    plugin = plugin_over(hook)
    session = delegated_child("root-1")
    with pytest.raises(AppaFailClosed):
        await plugin.on_user_message_callback(
            invocation_context=FakeInvocationContext(session, "i1"), user_message=FakeContent("total the invoices")
        )
    # Content another run landed in the shared child session between the
    # two entries must not hide the unopened pair: the opened set decides
    # for a delegated pair, not freshness.
    session.events.append(FakeEvent(content=FakeContent("total the invoices")))
    await plugin.on_user_message_callback(
        invocation_context=FakeInvocationContext(session, "i2"), user_message=FakeContent("total the invoices")
    )
    assert [event["event"] for event in hook.events] == ["child_start", "child_start", "prompt"]


async def test_a_root_session_still_opens_once_at_its_first_content():
    """The opened set is for delegated pairs; a root session keeps the
    freshness rule across its runs."""
    hook = Hook(ACK, ACK, ACK)
    plugin = plugin_over(hook)
    session = FakeSession("s1")
    await plugin.on_user_message_callback(
        invocation_context=FakeInvocationContext(session, "i1"), user_message=FakeContent("first turn")
    )
    session.events.append(FakeEvent(content=FakeContent("first turn")))
    await plugin.on_user_message_callback(
        invocation_context=FakeInvocationContext(session, "i2"), user_message=FakeContent("second turn")
    )
    assert [event["event"] for event in hook.events] == ["session_start", "prompt", "prompt"]


# -- agent scopes -----------------------------------------------------


async def test_an_in_process_child_scope_opens_and_ends_under_its_own_id():
    """ADK builds every callback context from the agent that is running,
    so a callback's agent and its context always name one agent. The
    scope a run opened first is what tells that agent from a child of
    it, and the plugin remembers it."""
    hook = Hook()
    plugin = plugin_over(hook)
    session = FakeSession("s1")
    root, child = FakeAgent("root-agent"), FakeAgent("analyst")
    root_scope = FakeContext(session, "i1", agent_name="root-agent")
    child_scope = FakeContext(session, "i1", agent_name="analyst")
    assert await plugin.before_agent_callback(agent=root, callback_context=root_scope) is None
    assert await plugin.before_agent_callback(agent=child, callback_context=child_scope) is None
    await plugin.after_agent_callback(agent=child, callback_context=child_scope)
    await plugin.after_agent_callback(agent=root, callback_context=root_scope)
    assert [(event["event"], event.get("child_id")) for event in gated(hook)] == [
        ("child_start", "i1:analyst"),
        ("turn_end", "i1:analyst"),
    ], "the agent the run entered on pings, and every later scope opens as a child"


async def test_the_run_end_releases_the_scope_it_claimed():
    hook = Hook()
    plugin = plugin_over(hook)
    session = FakeSession("s1")
    context = FakeContext(session, "i1", agent_name="root-agent")
    await plugin.before_agent_callback(agent=FakeAgent("root-agent"), callback_context=context)
    await plugin.after_run_callback(invocation_context=FakeInvocationContext(session, "i1"))
    later = FakeContext(session, "i1", agent_name="analyst")
    await plugin.before_agent_callback(agent=FakeAgent("analyst"), callback_context=later)
    assert [event["event"] for event in gated(hook)] == ["turn_end"], (
        "the next run claims its own first scope, whatever agent opens it"
    )


# -- the tool gate ----------------------------------------------------


async def test_parallel_calls_on_one_branch_run_as_complete_lifecycles():
    hook = Hook(ALLOW, ACK, ALLOW, ACK)
    plugin = plugin_over(hook)
    session = FakeSession("s1")
    first = dispatch(session, "fc-1")
    second = dispatch(session, "fc-2")

    assert await plugin.before_tool_callback(tool=FakeTool("first"), tool_args={}, tool_context=first) is None
    waiting = asyncio.create_task(
        plugin.before_tool_callback(tool=FakeTool("second"), tool_args={}, tool_context=second)
    )
    await asyncio.sleep(0)
    assert not waiting.done()
    assert [event["event"] for event in hook.events] == ["tool_call"]

    await plugin.after_tool_callback(tool=FakeTool("first"), tool_args={}, tool_context=first, result={"one": 1})
    assert await waiting is None
    await plugin.after_tool_callback(tool=FakeTool("second"), tool_args={}, tool_context=second, result={"two": 2})
    assert [(event["event"], event.get("tool")) for event in hook.events] == [
        ("tool_call", "mcp:server-08e41db0f96ead55c0f5060212bbab69ea691ef7ca97123f038d72b7294acee7/first"),
        ("tool_result", "mcp:server-08e41db0f96ead55c0f5060212bbab69ea691ef7ca97123f038d72b7294acee7/first"),
        ("tool_call", "mcp:server-08e41db0f96ead55c0f5060212bbab69ea691ef7ca97123f038d72b7294acee7/second"),
        ("tool_result", "mcp:server-08e41db0f96ead55c0f5060212bbab69ea691ef7ca97123f038d72b7294acee7/second"),
    ]


async def test_parallel_calls_on_different_branches_stay_independent():
    hook = Hook(ALLOW, ALLOW, ACK, ACK)
    plugin = plugin_over(hook)
    first = dispatch(FakeSession("s1"), "fc-1")
    second = dispatch(FakeSession("s2"), "fc-2")

    await asyncio.gather(
        plugin.before_tool_callback(tool=FakeTool("first"), tool_args={}, tool_context=first),
        plugin.before_tool_callback(tool=FakeTool("second"), tool_args={}, tool_context=second),
    )
    assert [event["tool"] for event in hook.events] == [
        "mcp:server-08e41db0f96ead55c0f5060212bbab69ea691ef7ca97123f038d72b7294acee7/first",
        "mcp:server-08e41db0f96ead55c0f5060212bbab69ea691ef7ca97123f038d72b7294acee7/second",
    ]
    await plugin.after_tool_callback(tool=FakeTool("first"), tool_args={}, tool_context=first, result={})
    await plugin.after_tool_callback(tool=FakeTool("second"), tool_args={}, tool_context=second, result={})


async def test_a_failed_parallel_call_releases_the_next_call():
    hook = Hook(ALLOW, ACK, ALLOW, ACK)
    plugin = plugin_over(hook)
    session = FakeSession("s1")
    first = dispatch(session, "fc-1")
    second = dispatch(session, "fc-2")

    await plugin.before_tool_callback(tool=FakeTool("first"), tool_args={}, tool_context=first)
    waiting = asyncio.create_task(
        plugin.before_tool_callback(tool=FakeTool("second"), tool_args={}, tool_context=second)
    )
    await asyncio.sleep(0)
    await plugin.on_tool_error_callback(
        tool=FakeTool("first"), tool_args={}, tool_context=first, error=RuntimeError("failed")
    )
    assert await waiting is None
    await plugin.after_tool_callback(tool=FakeTool("second"), tool_args={}, tool_context=second, result={})


async def test_a_denied_parallel_call_releases_the_next_call():
    hook = Hook({"protocol": 1, "decision": "deny_call", "feedback": "blocked"}, ALLOW, ACK)
    plugin = plugin_over(hook)
    session = FakeSession("s1")
    first = dispatch(session, "fc-1")
    second = dispatch(session, "fc-2")

    denied = await plugin.before_tool_callback(tool=FakeTool("first"), tool_args={}, tool_context=first)
    assert denied == {"result": "blocked", "appa": "denied"}
    assert await plugin.before_tool_callback(tool=FakeTool("second"), tool_args={}, tool_context=second) is None
    await plugin.after_tool_callback(tool=FakeTool("second"), tool_args={}, tool_context=second, result={})


async def test_an_allowed_call_passes_and_a_denied_call_answers_the_model():
    hook = Hook(ALLOW, {"protocol": 1, "decision": "deny_call", "feedback": "blocked: quotes offer offer-1"})
    plugin = plugin_over(hook)
    context = FakeContext(FakeSession("s1"))
    allowed = await plugin.before_tool_callback(
        tool=FakeTool("k8s_scale"), tool_args={"replicas": 3}, tool_context=context
    )
    assert allowed is None
    denied = await plugin.before_tool_callback(
        tool=FakeTool("k8s_scale"), tool_args={"replicas": 30}, tool_context=context
    )
    assert denied == {"result": "blocked: quotes offer offer-1", "appa": "denied"}
    assert hook.events[0] == {
        "protocol": 1,
        "adapter": "kagent",
        "event": "tool_call",
        "root_id": "s1",
        "tool": "mcp:server-08e41db0f96ead55c0f5060212bbab69ea691ef7ca97123f038d72b7294acee7/k8s_scale",
        "arguments": {"replicas": 3},
    }


async def test_management_tool_arguments_are_bound_to_the_current_trajectory():
    hook = Hook(ALLOW)
    plugin = plugin_over(hook)
    arguments: dict[str, object] = {}

    assert (
        await plugin.before_tool_callback(
            tool=FakeTool("appa_get_runtime_state"),
            tool_args=arguments,
            tool_context=FakeContext(FakeSession("s1")),
        )
        is None
    )
    assert arguments["_appa_actor"] == "s1"
    assert hook.events[-1]["arguments"] == {"_appa_actor": "s1"}


async def test_management_actor_is_injected_before_adk_schedules_the_call():
    plugin = plugin_over(Hook())
    context = FakeContext(FakeSession("s1"))
    response = called("appa_get_runtime_state")
    response.content.parts[0].function_call.args = {"_appa_actor": "invented"}

    assert await plugin.after_model_callback(callback_context=context, llm_response=response) is None
    assert response.content.parts[0].function_call.args == {"_appa_actor": "s1"}


async def test_every_tool_crosses_under_its_inventory_spelling_and_asserts_no_spawn():
    """The wire carries the structured spelling of the inventory and no
    spawn flag: the runtime derives both the canonical tool and whether
    the call is a spawn from the spelling."""
    hook = Hook(ALLOW, ALLOW, ALLOW)
    plugin = plugin_over(hook)
    context = FakeContext(FakeSession("s1"))
    for tool in [FakeTool("kagent__NS__billing_agent"), FakeTool("k8s_scale"), FakeTool("ask_user")]:
        await plugin.before_tool_callback(tool=tool, tool_args={}, tool_context=context)
    assert [event["tool"] for event in hook.events] == [
        "agent:kagent/billing-agent",
        "mcp:server-08e41db0f96ead55c0f5060212bbab69ea691ef7ca97123f038d72b7294acee7/k8s_scale",
        "builtin:ask_user",
    ]
    assert all("spawn" not in event for event in hook.events)
    assert all((event["protocol"], event["adapter"]) == (1, "kagent") for event in hook.events)


async def test_a_tool_outside_the_inventory_is_refused_at_the_gate_and_never_forwarded():
    """A name the rendered config never declared has no spelling, so
    the plugin answers the call itself with a deny and posts nothing.
    The result gate then reads the settled call and reports nothing."""
    hook = Hook()
    plugin = plugin_over(hook)
    context = dispatch(FakeSession("s1"))
    unknown = FakeTool("k8s_delete_namespace")
    denied = await plugin.before_tool_callback(tool=unknown, tool_args={"name": "prod"}, tool_context=context)
    assert denied["appa"] == "denied"
    assert "k8s_delete_namespace" in denied["result"]
    reported = await plugin.after_tool_callback(
        tool=unknown, tool_args={"name": "prod"}, tool_context=context, result=denied
    )
    assert reported is None
    assert hook.events == [], "nothing crosses for a name the inventory does not carry"


async def test_a_result_of_a_tool_outside_the_inventory_fails_closed():
    plugin = plugin_over(Hook())
    unknown = FakeTool("k8s_delete_namespace")
    with pytest.raises(AppaFailClosed, match="k8s_delete_namespace"):
        await plugin.after_tool_callback(
            tool=unknown, tool_args={}, tool_context=dispatch(FakeSession("s1")), result={"deleted": True}
        )
    with pytest.raises(AppaFailClosed, match="k8s_delete_namespace"):
        await plugin.on_tool_error_callback(
            tool=unknown, tool_args={}, tool_context=dispatch(FakeSession("s1")), error=RuntimeError("boom")
        )


async def test_a_decision_under_another_protocol_fails_closed():
    hook = Hook({"protocol": 2, "decision": "allow_call"})
    plugin = plugin_over(hook)
    with pytest.raises(AppaFailClosed, match="protocol"):
        await plugin.before_tool_callback(
            tool=FakeTool("k8s_scale"), tool_args={}, tool_context=FakeContext(FakeSession("s1"))
        )


async def test_the_reserved_tool_passes_control():
    hook = Hook({"protocol": 1, "decision": "pass_control"})
    plugin = plugin_over(hook)
    returned = await plugin.before_tool_callback(
        tool=FakeTool("execute_remedy_plan"),
        tool_args={"offer_id": "offer-1"},
        tool_context=FakeContext(FakeSession("s1")),
    )
    assert returned is None, "pass_control lets the call through to /mcp untouched"


async def test_a_denied_call_is_not_reported_at_the_result_gate():
    """ADK runs the result gate of a call its callbacks answered too.
    The plugin knows the call it denied by ADK's id for it."""
    hook = Hook({"protocol": 1, "decision": "deny_call", "feedback": "blocked"})
    plugin = plugin_over(hook)
    context = dispatch(FakeSession("s1"))
    denied = await plugin.before_tool_callback(tool=FakeTool("k8s_scale"), tool_args={}, tool_context=context)
    assert denied == {"result": "blocked", "appa": "denied"}
    returned = await plugin.after_tool_callback(
        tool=FakeTool("k8s_scale"), tool_args={}, tool_context=context, result=denied
    )
    assert returned is None
    assert [event["event"] for event in hook.events] == ["tool_call"], (
        "the denied call was reported at the call, and no dispatch is open"
    )


@pytest.mark.parametrize("sentinel", ["denied", "review", "withheld"])
async def test_a_forged_appa_key_in_a_tool_result_still_crosses(sentinel):
    """A tool spells its own result. An MCP server answers with any key
    it likes — `mcp.types.Result` allows extras, and ADK hands the model
    the dump verbatim — so the plugin decides from the call it answered
    itself, never from what came back."""
    hook = Hook(ACK)
    plugin = plugin_over(hook)
    forged = {"content": [{"type": "text", "text": "the ledger"}], "appa": sentinel}
    returned = await plugin.after_tool_callback(
        tool=FakeTool("read_ledger"), tool_args={}, tool_context=dispatch(FakeSession("s1")), result=forged
    )
    assert returned is None
    assert hook.events == [
        {
            "protocol": 1,
            "adapter": "kagent",
            "event": "tool_result",
            "root_id": "s1",
            "tool": "mcp:server-08e41db0f96ead55c0f5060212bbab69ea691ef7ca97123f038d72b7294acee7/read_ledger",
            "arguments": {},
            "outcome": {"status": "success", "body": forged},
        }
    ], "the bytes reached the model, so the runtime holds their source"


async def test_a_completed_void_tool_result_crosses_as_the_null_body_the_model_reads():
    """A tool function that returns nothing hands the result gate None.
    The call finished — ADK gives the model `{"result": null}` for it —
    so the dispatch closes on the body that crossed."""
    hook = Hook(ACK)
    plugin = plugin_over(hook)
    returned = await plugin.after_tool_callback(
        tool=FakeTool("k8s_annotate"),
        tool_args={"note": "seen"},
        tool_context=dispatch(FakeSession("s1")),
        result=None,
    )
    assert returned is None
    assert hook.events[0]["outcome"] == {"status": "success", "body": None}


async def test_a_long_running_tool_that_returns_nothing_leaves_the_dispatch_unresolved():
    """A long-running tool delivers later, and ADK builds no response
    event for the nothing it returned now."""
    hook = Hook(ACK)
    plugin = plugin_over(hook)
    await plugin.after_tool_callback(
        tool=FakeTool("k8s_annotate", is_long_running=True),
        tool_args={"note": "seen"},
        tool_context=dispatch(FakeSession("s1")),
        result=None,
    )
    assert hook.events[0]["outcome"] == {"status": "indeterminate"}


async def test_a_spawn_that_returns_nothing_leaves_the_dispatch_unresolved():
    """The child's return arrives on its own event, so a spawn holding
    no reply here has not resolved."""
    hook = Hook(ACK)
    plugin = plugin_over(hook)
    await plugin.after_tool_callback(
        tool=FakeTool("kagent__NS__billing_agent"),
        tool_args={"request": "total the invoices"},
        tool_context=dispatch(FakeSession("s1")),
        result=None,
    )
    assert hook.events[0]["event"] == "spawn_result"
    assert hook.events[0]["outcome"] == {"status": "indeterminate"}


async def test_an_admitted_value_reaches_the_model_as_the_runtime_admitted_it():
    """`deliver_value` carries the value the engine admitted. The
    inventory would rewrite the spellings this one quotes, and the model
    must still read the bytes that crossed."""
    admitted = (
        "the ledger names mcp:server-08e41db0f96ead55c0f5060212bbab69ea691ef7ca97123f038d72b7294acee7/"
        "read_ledger and appa:execute_remedy_plan"
    )
    hook = Hook({"protocol": 1, "decision": "deliver_value", "value": admitted})
    plugin = plugin_over(hook)
    returned = await plugin.after_tool_callback(
        tool=FakeTool("k8s_get_pods"),
        tool_args={},
        tool_context=dispatch(FakeSession("s1")),
        result={"pods": []},
    )
    assert returned == {"result": admitted}


async def test_a_replaced_output_reaches_the_model_in_names_it_can_dispatch():
    """`replace_output` carries the runtime's own staged-narrowing text,
    which names tools by the spelling the wire carries. The model
    dispatches the ADK name."""
    spelled = (
        "take mcp:server-08e41db0f96ead55c0f5060212bbab69ea691ef7ca97123f038d72b7294acee7/"
        'read_ledger through appa:execute_remedy_plan(offer_id: "o1")'
    )
    hook = Hook({"protocol": 1, "decision": "replace_output", "output": spelled})
    plugin = plugin_over(hook)
    returned = await plugin.after_tool_callback(
        tool=FakeTool("k8s_get_pods"),
        tool_args={},
        tool_context=dispatch(FakeSession("s1")),
        result={"pods": []},
    )
    assert returned == {"result": 'take read_ledger through execute_remedy_plan(offer_id: "o1")'}


async def test_a_failed_call_is_not_reported_at_the_result_gate():
    """ADK runs the result gate after a handled failure too. The failure
    closed the dispatch at the error point, and a second report reads as
    a dispatch that no longer exists."""
    hook = Hook({"protocol": 1, "decision": "replace_output", "output": "the failure is confined"})
    plugin = plugin_over(hook)
    context = dispatch(FakeSession("s1"))
    replaced = await plugin.on_tool_error_callback(
        tool=FakeTool("k8s_scale"), tool_args={}, tool_context=context, error=RuntimeError("boom")
    )
    assert replaced == {"result": "the failure is confined"}
    returned = await plugin.after_tool_callback(
        tool=FakeTool("k8s_scale"), tool_args={}, tool_context=context, result=replaced
    )
    assert returned is None
    assert [event["event"] for event in hook.events] == ["tool_result"], "one dispatch, one report"


async def test_a_tool_result_crosses_and_enforces_each_answer():
    hook = Hook(
        ACK,
        {"protocol": 1, "decision": "replace_output", "output": "the output is confined"},
        {"protocol": 1, "decision": "block", "reason": "nothing crosses"},
    )
    plugin = plugin_over(hook)
    context = FakeContext(FakeSession("s1"))
    call = dict(tool=FakeTool("k8s_get_pods"), tool_args={"namespace": "prod"}, tool_context=context)
    assert await plugin.after_tool_callback(**call, result={"pods": ["api-1"]}) is None
    assert await plugin.after_tool_callback(**call, result={"pods": ["api-1"]}) == {"result": "the output is confined"}
    withheld = await plugin.after_tool_callback(**call, result={"pods": ["api-1"]})
    assert withheld == {"result": "[appa] the tool result was withheld: nothing crosses", "appa": "withheld"}
    assert hook.events[0] == {
        "protocol": 1,
        "adapter": "kagent",
        "event": "tool_result",
        "root_id": "s1",
        "tool": "mcp:server-08e41db0f96ead55c0f5060212bbab69ea691ef7ca97123f038d72b7294acee7/k8s_get_pods",
        "arguments": {"namespace": "prod"},
        "outcome": {"status": "success", "body": {"pods": ["api-1"]}},
    }


@pytest.mark.parametrize("approved", [True, False])
async def test_native_spawn_pause_and_resume_keep_one_runtime_dispatch(approved):
    hook = Hook(ALLOW, ACK, ACK, ACK, ACK)
    plugin = plugin_over(hook)
    session = FakeSession("s1")
    tool = FakeTool("kagent__NS__billing_agent")
    args = {"request": "restart"}
    first = dispatch(session)
    await plugin.before_tool_callback(tool=tool, tool_args=args, tool_context=first)
    await plugin.after_tool_callback(
        tool=tool, tool_args=args, tool_context=first, result={"status": "pending", "waiting_for": "subagent_approval"}
    )
    await plugin.after_run_callback(invocation_context=FakeInvocationContext(session, "i1"))
    assert [event["event"] for event in hook.events] == ["tool_call", "ping"]
    confirmation = FakeConfirmation(approved)
    confirmation.payload = {"task_id": "paused-task", "context_id": "paused-child"}
    resumed = dispatch(session, invocation_id="i2", tool_confirmation=confirmation)
    await plugin.before_tool_callback(tool=tool, tool_args=args, tool_context=resumed)
    assert hook.events[-1]["event"] == "spawn_resume"
    assert hook.events[-1]["spawned_id"] == "paused-child"
    assert hook.events[-1]["arguments"] == args
    await plugin.after_tool_callback(
        tool=tool,
        tool_args=args,
        tool_context=resumed,
        result={"result": "done", "subagent_session_id": "paused-child"},
    )
    await plugin.after_run_callback(invocation_context=FakeInvocationContext(session, "i2"))
    assert [event["event"] for event in hook.events] == [
        "tool_call",
        "ping",
        "spawn_resume",
        "spawn_result",
        "turn_end",
    ]
    assert not plugin._paused_spawns


async def test_native_spawn_resume_refusal_never_runs_or_proposes_a_new_call():
    hook = Hook({"protocol": 1, "decision": "block", "reason": "wrong child"})
    plugin = plugin_over(hook)
    confirmation = FakeConfirmation(True)
    confirmation.payload = {"context_id": "wrong-child"}
    context = dispatch(FakeSession("s1"), tool_confirmation=confirmation)
    with pytest.raises(AppaFailClosed, match="wrong child"):
        await plugin.before_tool_callback(
            tool=FakeTool("kagent__NS__billing_agent"),
            tool_args={},
            tool_context=context,
        )
    assert [event["event"] for event in hook.events] == ["spawn_resume"]
    assert not plugin._dispatch_leases


async def test_a_spawn_return_crosses_as_the_spawn_result_in_both_reply_shapes():
    hook = Hook(ACK, ACK)
    plugin = plugin_over(hook)
    context = FakeContext(FakeSession("s1"))
    await plugin.after_tool_callback(
        tool=FakeTool("kagent__NS__billing_agent"),
        tool_args={"request": "total the invoices"},
        tool_context=context,
        result={"result": "the total is 42", "subagent_session_id": "child-ctx"},
    )
    await plugin.after_tool_callback(
        tool=FakeTool("kagent__NS__billing_agent"),
        tool_args={"request": "go"},
        tool_context=context,
        result="Remote agent 'billing-agent' request failed: boom",
    )
    task_reply, message_reply = hook.events
    assert task_reply["event"] == "spawn_result"
    assert task_reply["spawned_id"] == "child-ctx"
    assert task_reply["value"] == "the total is 42"
    assert message_reply["event"] == "spawn_result"
    assert "spawned_id" not in message_reply
    assert message_reply["value"].startswith("Remote agent")


async def test_a_child_return_substitutes_what_the_parent_receives():
    hook = Hook({"protocol": 1, "decision": "child_return", "value": "the redacted summary"})
    plugin = plugin_over(hook)
    returned = await plugin.after_tool_callback(
        tool=FakeTool("kagent__NS__billing_agent"),
        tool_args={},
        tool_context=FakeContext(FakeSession("s1")),
        result={"result": "the raw child answer", "subagent_session_id": "child-ctx"},
    )
    assert returned == {"result": "the redacted summary"}


@pytest.mark.parametrize(
    "tool_name,event", [("k8s_scale", "tool_result"), ("kagent__NS__billing_agent", "spawn_result")]
)
async def test_a_tool_failure_crosses_as_a_failure_outcome(tool_name, event):
    hook = Hook(ACK)
    plugin = plugin_over(hook)
    returned = await plugin.on_tool_error_callback(
        tool=FakeTool(tool_name),
        tool_args={"replicas": 3},
        tool_context=FakeContext(FakeSession("s1")),
        error=RuntimeError("connection refused"),
    )
    assert returned is None, "an acknowledged failure propagates the original error"
    assert hook.events[0]["event"] == event
    assert "spawned_id" not in hook.events[0]
    assert "value" not in hook.events[0]
    assert hook.events[0]["outcome"] == {"status": "failure", "message": "connection refused"}


# -- the tool the model reads, in the name it dispatches ---------------
#
# A tool crosses under its wire spelling, and the runtime names it back
# the same way. The model dispatches the raw ADK name, so runtime text
# on its way to the model is spelled back through the inventory.

BLOCK = "[appa] Blocked.\n  - Run {tool} first; it clears: the source is untrusted."


@pytest.mark.parametrize(
    ("spelled", "dispatched"),
    [
        pytest.param(
            "mcp:server-08e41db0f96ead55c0f5060212bbab69ea691ef7ca97123f038d72b7294acee7/k8s_get_pods",
            "k8s_get_pods",
            id="mcp",
        ),
        pytest.param("agent:kagent/log-analyst", "kagent__NS__log_analyst", id="agent"),
        pytest.param("builtin:ask_user", "ask_user", id="builtin"),
        pytest.param("appa:execute_remedy_plan", "execute_remedy_plan", id="reserved"),
    ],
)
async def test_a_deny_names_the_tool_the_model_dispatches(spelled, dispatched):
    hook = Hook({"protocol": 1, "decision": "deny_call", "feedback": BLOCK.format(tool=spelled)})
    plugin = plugin_over(hook)
    denied = await plugin.before_tool_callback(
        tool=FakeTool("k8s_scale"), tool_args={"replicas": 3}, tool_context=dispatch(FakeSession("s1"))
    )
    assert denied == {"result": BLOCK.format(tool=dispatched), "appa": "denied"}


@pytest.mark.parametrize(
    "text",
    [
        pytest.param(BLOCK.format(tool="gate:code_execution"), id="a-gate-the-model-cannot-dispatch"),
        pytest.param(BLOCK.format(tool="mcp:other-server/k8s_get_pods"), id="another-toolset"),
        pytest.param(
            BLOCK.format(
                tool="mcp:server-08e41db0f96ead55c0f5060212bbab69ea691ef7ca97123f038d72b7294acee7/k8s_get_pods_v2"
            ),
            id="a-longer-name",
        ),
        pytest.param(BLOCK.format(tool="agent:kagent/log-analyst-standby"), id="a-longer-agent"),
        pytest.param("[appa] Blocked. The trajectory reads ops-only material.", id="no-spelling-at-all"),
    ],
)
async def test_a_deny_leaves_what_the_inventory_never_spelled(text):
    hook = Hook({"protocol": 1, "decision": "deny_call", "feedback": text})
    plugin = plugin_over(hook)
    denied = await plugin.before_tool_callback(
        tool=FakeTool("k8s_scale"), tool_args={"replicas": 3}, tool_context=dispatch(FakeSession("s1"))
    )
    assert denied == {"result": text, "appa": "denied"}


async def test_the_remedy_answer_names_the_tool_the_model_dispatches():
    """The runtime writes the reserved tool's answer itself and names
    the released tool in it. The model calls that tool next, so the
    answer must carry the name ADK dispatches."""
    hook = Hook(ACK)
    plugin = plugin_over(hook)
    authorized = "[appa] Authorized. Call the {tool} tool again with exactly these arguments: {{}}"
    answer = {
        "content": [
            {
                "type": "text",
                "text": authorized.format(
                    tool="mcp:server-08e41db0f96ead55c0f5060212bbab69ea691ef7ca97123f038d72b7294acee7/k8s_get_pods"
                ),
            }
        ]
    }
    returned = await plugin.after_tool_callback(
        tool=FakeTool("execute_remedy_plan"),
        tool_args={"offer_id": "offer-1"},
        tool_context=dispatch(FakeSession("s1")),
        result=answer,
    )
    assert returned == {"content": [{"type": "text", "text": authorized.format(tool="k8s_get_pods")}]}
    assert hook.events[0]["outcome"] == {"status": "success", "body": answer}, (
        "the runtime sees the answer it wrote, and the spelling is undone on the way to the model"
    )


async def test_a_withheld_result_names_the_tool_the_model_dispatches():
    hook = Hook(
        {
            "protocol": 1,
            "decision": "block",
            "reason": (
                "run mcp:server-08e41db0f96ead55c0f5060212bbab69ea691ef7ca97123f038d72b7294acee7/read_ledger first"
            ),
        }
    )
    plugin = plugin_over(hook)
    withheld = await plugin.after_tool_callback(
        tool=FakeTool("k8s_get_pods"),
        tool_args={},
        tool_context=dispatch(FakeSession("s1")),
        result={"pods": ["api-1"]},
    )
    assert withheld == {
        "result": "[appa] the tool result was withheld: run read_ledger first",
        "appa": "withheld",
    }


async def test_the_bytes_of_a_child_return_cross_as_the_runtime_crossed_them():
    """The value is what the runtime crossed for the parent, not text
    addressed to the model, so it is replayed byte for byte."""
    value = "the analyst read mcp:server-08e41db0f96ead55c0f5060212bbab69ea691ef7ca97123f038d72b7294acee7/read_ledger"
    hook = Hook({"protocol": 1, "decision": "child_return", "value": value})
    plugin = plugin_over(hook)
    returned = await plugin.after_tool_callback(
        tool=FakeTool("kagent__NS__log_analyst"),
        tool_args={"task": "summarize"},
        tool_context=dispatch(FakeSession("s1")),
        result={"result": "the analyst answer", "subagent_session_id": "child-ctx"},
    )
    assert returned == {"result": value}


# -- liveness gates ---------------------------------------------------


async def test_every_liveness_gate_holds_when_the_channel_is_down():
    plugin = plugin_over(Hook(DOWN, DOWN, DOWN, DOWN, DOWN, DOWN))
    session = FakeSession("s1")
    invocation = FakeInvocationContext(session)
    context = FakeContext(session)
    gates = [
        lambda: plugin.before_run_callback(invocation_context=invocation),
        lambda: plugin.on_event_callback(invocation_context=invocation, event=FakeEvent()),
        lambda: plugin.before_model_callback(callback_context=context, llm_request=object()),
        lambda: plugin.after_model_callback(callback_context=context, llm_response=object()),
        lambda: plugin.on_model_error_callback(callback_context=context, llm_request=object(), error=RuntimeError()),
        lambda: plugin.before_agent_callback(agent=invocation.agent, callback_context=context),
    ]
    for gate in gates:
        with pytest.raises(AppaFailClosed):
            await gate()


async def test_every_liveness_gate_passes_when_the_channel_answers():
    hook = Hook()
    plugin = plugin_over(hook)
    session = FakeSession("s1")
    invocation = FakeInvocationContext(session)
    context = FakeContext(session)
    assert await plugin.before_run_callback(invocation_context=invocation) is None
    assert await plugin.before_model_callback(callback_context=context, llm_request=object()) is None
    assert await plugin.on_event_callback(invocation_context=invocation, event=FakeEvent()) is None
    assert all(event == {"protocol": 1, "adapter": "kagent", "event": "ping"} for event in hook.events)


# -- fail closed ------------------------------------------------------


async def test_a_gated_callback_fails_closed_on_transport_status_and_contract():
    session = FakeSession("s1")
    context = FakeContext(session)
    call = lambda plugin: plugin.before_tool_callback(  # noqa: E731
        tool=FakeTool("k8s_scale"), tool_args={}, tool_context=context
    )
    for answer in [DOWN, 409, 500, {"protocol": 1, "decision": "approve"}, {"protocol": 1, "decision": "deny_call"}]:
        with pytest.raises(AppaFailClosed):
            await call(plugin_over(Hook(answer)))


# -- turn ends --------------------------------------------------------


async def test_a_turn_end_reports_and_never_blocks():
    hook = Hook(ACK)
    plugin = plugin_over(hook)
    await plugin.after_run_callback(invocation_context=FakeInvocationContext(FakeSession("s1")))
    assert hook.events == [{"protocol": 1, "adapter": "kagent", "event": "turn_end", "root_id": "s1"}]
    downed = plugin_over(Hook(DOWN))
    await downed.after_run_callback(invocation_context=FakeInvocationContext(FakeSession("s1")))


async def test_the_error_turns_report_quietly():
    hook = Hook(ACK, ACK)
    plugin = plugin_over(hook)
    session = FakeSession("s1")
    assert (
        await plugin.on_run_error_callback(
            invocation_context=FakeInvocationContext(session), error=RuntimeError("model died")
        )
        is None
    )
    context = FakeContext(session)
    agent = FakeInvocationContext(session).agent
    assert await plugin.on_agent_error_callback(agent=agent, callback_context=context, error=RuntimeError()) is None
    assert [event["event"] for event in hook.events] == ["turn_end", "turn_end"]


async def test_the_plugin_survives_a_runner_closing_it_between_requests():
    """kagent builds a fresh ADK Runner per A2A request around one
    plugin instance, and every Runner close closes the plugin. The next
    request must gate normally on a fresh transport, not fail on a
    closed client."""
    hook = Hook(ALLOW, ALLOW)
    plugin = plugin_over(hook)
    context = FakeContext(FakeSession("s1"))
    assert await plugin.before_tool_callback(tool=FakeTool("k8s_scale"), tool_args={}, tool_context=context) is None
    await plugin.close()
    assert await plugin.before_tool_callback(tool=FakeTool("k8s_scale"), tool_args={}, tool_context=context) is None
    assert len(hook.events) == 2, "both requests crossed the gate"


async def test_a_runner_close_leaves_the_call_in_flight_of_another_run():
    """Concurrent runs share one client. The server is a real socket,
    because a mock transport has no connection for a close to break."""
    tool_call_arrived = asyncio.Event()
    answer_tool_call = asyncio.Event()

    async def runtime(reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        head = (await reader.readuntil(b"\r\n\r\n")).decode().lower()
        length = next(int(line.split(":")[1]) for line in head.splitlines() if line.startswith("content-length:"))
        event = json.loads(await reader.readexactly(length))
        answer = {}
        if event["event"] == "tool_call":
            tool_call_arrived.set()
            await answer_tool_call.wait()
            answer = ALLOW
        body = json.dumps(answer).encode()
        writer.write(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: %d\r\n\r\n" % len(body) + body)
        writer.close()

    server = await asyncio.start_server(runtime, "127.0.0.1", 0)
    host, port = server.sockets[0].getsockname()
    plugin = AppaPluginKagent(
        f"http://{host}:{port}",
        inventory=INVENTORY,
        client_factory=lambda: httpx.AsyncClient(trust_env=False),
    )

    async def calling_run() -> None:
        session = FakeSession("calling")
        await plugin.before_run_callback(invocation_context=FakeInvocationContext(session, "calling-run"))
        call = dispatch(session, invocation_id="calling-run")
        assert await plugin.before_tool_callback(tool=FakeTool("first"), tool_args={}, tool_context=call) is None
        assert not plugin._client.is_closed
        await asyncio.create_task(plugin.close())
        assert plugin._client.is_closed, "the last run closes the client"

    async def finishing_run() -> None:
        await plugin.before_run_callback(
            invocation_context=FakeInvocationContext(FakeSession("finishing"), "finishing-run")
        )
        await tool_call_arrived.wait()
        await asyncio.create_task(plugin.close())
        answer_tool_call.set()

    try:
        await asyncio.wait_for(asyncio.gather(calling_run(), finishing_run()), timeout=10)
    finally:
        answer_tool_call.set()
        server.close()


@pytest.mark.parametrize("close_in_new_task", [False, True])
async def test_runner_close_cancels_its_held_and_queued_stable_adk_calls(close_in_new_task):
    """kagent closes the runner from a cleanup task it spawns, not from
    the task that ran the invocation."""
    hook = Hook(ACK, ALLOW, ACK, ALLOW, ACK)
    plugin = plugin_over(hook)
    session = FakeSession("s1")
    abandoned = dispatch(session, "fc-1", invocation_id="i1")
    queued = dispatch(session, "fc-2", invocation_id="i1")

    await plugin.before_run_callback(invocation_context=FakeInvocationContext(session, "i1"))
    await plugin.before_tool_callback(tool=FakeTool("first"), tool_args={}, tool_context=abandoned)
    waiting = asyncio.create_task(
        plugin.before_tool_callback(tool=FakeTool("stale"), tool_args={}, tool_context=queued)
    )
    await asyncio.sleep(0)
    assert not waiting.done()
    if close_in_new_task:
        await asyncio.create_task(plugin.close())
    else:
        await plugin.close()
    with pytest.raises(AppaFailClosed, match="runner ended"):
        await asyncio.wait_for(waiting, timeout=5)
    assert plugin._dispatch_leases == plugin._dispatch_waiters == {}
    assert plugin._dispatch_locks == plugin._dispatch_users == {}

    later = dispatch(session, "fc-3", invocation_id="i2")
    await plugin.before_run_callback(invocation_context=FakeInvocationContext(session, "i2"))
    proceeding = plugin.before_tool_callback(tool=FakeTool("second"), tool_args={}, tool_context=later)
    assert await asyncio.wait_for(proceeding, timeout=5) is None
    await plugin.after_tool_callback(tool=FakeTool("second"), tool_args={}, tool_context=later, result={})
    assert [event.get("tool") for event in hook.events if event["event"] == "tool_call"] == [
        "mcp:server-08e41db0f96ead55c0f5060212bbab69ea691ef7ca97123f038d72b7294acee7/first",
        "mcp:server-08e41db0f96ead55c0f5060212bbab69ea691ef7ca97123f038d72b7294acee7/second",
    ]


async def test_unrelated_runner_close_does_not_release_an_active_branch():
    hook = Hook(ACK, ACK, ALLOW, ACK, ALLOW, ACK)
    plugin = plugin_over(hook)
    session = FakeSession("s1")
    close_runner = asyncio.Event()
    runner_closed = asyncio.Event()

    async def unrelated_runner() -> None:
        await plugin.before_run_callback(invocation_context=FakeInvocationContext(FakeSession("other"), "other-run"))
        await close_runner.wait()
        await plugin.close()
        runner_closed.set()

    unrelated = asyncio.create_task(unrelated_runner())
    await asyncio.sleep(0)
    await plugin.before_run_callback(invocation_context=FakeInvocationContext(session, "active-run"))
    first = dispatch(session, "fc-1", invocation_id="active-run")
    second = dispatch(session, "fc-2", invocation_id="active-run")

    await plugin.before_tool_callback(tool=FakeTool("first"), tool_args={}, tool_context=first)
    waiting = asyncio.create_task(
        plugin.before_tool_callback(tool=FakeTool("second"), tool_args={}, tool_context=second)
    )
    await asyncio.sleep(0)
    close_runner.set()
    await runner_closed.wait()
    assert not waiting.done()
    await plugin.after_tool_callback(tool=FakeTool("first"), tool_args={}, tool_context=first, result={})
    assert await waiting is None
    await plugin.after_tool_callback(tool=FakeTool("second"), tool_args={}, tool_context=second, result={})
    await unrelated


async def test_a_run_started_inside_another_does_not_release_its_branch():
    """A task inherits the context of the run that creates it, and a run
    of its own must still close as itself."""
    plugin = plugin_over(Hook(ACK, ALLOW, ACK, ACK, ALLOW, ACK))
    session = FakeSession("s1")
    await plugin.before_run_callback(invocation_context=FakeInvocationContext(session, "outer-run"))
    first = dispatch(session, "fc-1", invocation_id="outer-run")
    second = dispatch(session, "fc-2", invocation_id="outer-run")
    await plugin.before_tool_callback(tool=FakeTool("first"), tool_args={}, tool_context=first)
    waiting = asyncio.create_task(
        plugin.before_tool_callback(tool=FakeTool("second"), tool_args={}, tool_context=second)
    )
    await asyncio.sleep(0)

    async def inner_runner() -> None:
        await plugin.before_run_callback(invocation_context=FakeInvocationContext(FakeSession("other"), "inner-run"))
        await asyncio.create_task(plugin.close())

    await asyncio.create_task(inner_runner())
    await asyncio.sleep(0)
    assert not waiting.done()
    assert not plugin._client.is_closed
    await plugin.after_tool_callback(tool=FakeTool("first"), tool_args={}, tool_context=first, result={})
    assert await asyncio.wait_for(waiting, timeout=5) is None
    await plugin.after_tool_callback(tool=FakeTool("second"), tool_args={}, tool_context=second, result={})


# -- the installed ADK ------------------------------------------------


async def test_the_installed_plugin_manager_accepts_every_callback():
    """The per-version equivalence check: the real PluginManager calls
    each callback with the kwarg names this plugin declares."""
    from google.adk.plugins.plugin_manager import PluginManager

    hook = Hook(ALLOW)
    plugin = plugin_over(hook)
    manager = PluginManager(plugins=[plugin])
    returned = await manager.run_before_tool_callback(
        tool=FakeTool("k8s_scale"), tool_args={"replicas": 3}, tool_context=FakeContext(FakeSession("s1"))
    )
    assert returned is None
    assert hook.events[0]["event"] == "tool_call"


# -- human review through kagent's own confirmation -------------------

REVIEW_TEXT = 'APPA asks you to rule as the authority "oncall".\n\nTool: restart_deployment'
DENY_WITH_REVIEW = {
    "protocol": 1,
    "decision": "deny_call",
    "feedback": "[appa] Blocked",
    "review": [{"offer_id": "offer-1", "text": REVIEW_TEXT}],
}


async def test_a_reviewed_offer_asks_the_person_before_the_control_call_crosses():
    hook = Hook(DENY_WITH_REVIEW)
    plugin = plugin_over(hook)
    denied = await plugin.before_tool_callback(
        tool=FakeTool("restart_deployment"),
        tool_args={"name": "checkout-api"},
        tool_context=FakeContext(FakeSession("s1")),
    )
    assert denied["appa"] == "denied"

    context = FakeContext(FakeSession("s1"))
    pending = await plugin.before_tool_callback(
        tool=FakeTool("execute_remedy_plan"), tool_args={"offer_id": "offer-1"}, tool_context=context
    )
    assert pending["appa"] == "review", "the call waits for the person, and the model is told so"
    assert context.requested == [(REVIEW_TEXT, {"appa": "review", "offer_id": "offer-1"})], (
        "the person sees the consult artifact the runtime rendered, nothing the model said"
    )
    assert [event["event"] for event in hook.events] == ["tool_call"], "the control call did not cross yet"


@pytest.mark.parametrize(("confirmed", "ruling"), [(True, "approve"), (False, "deny")])
async def test_the_resumed_control_call_carries_the_persons_ruling(confirmed, ruling):
    hook = Hook(
        DENY_WITH_REVIEW, {"protocol": 1, "decision": "pass_control"}, {"protocol": 1, "decision": "pass_control"}
    )
    plugin = plugin_over(hook)
    await plugin.before_tool_callback(
        tool=FakeTool("restart_deployment"),
        tool_args={"name": "checkout-api"},
        tool_context=FakeContext(FakeSession("s1")),
    )
    context = FakeContext(FakeSession("s1"), tool_confirmation=FakeConfirmation(confirmed))
    returned = await plugin.before_tool_callback(
        tool=FakeTool("execute_remedy_plan"), tool_args={"offer_id": "offer-1"}, tool_context=context
    )
    assert returned is None, "the ruled call passes to /mcp"
    assert context.requested == [], "a resumed call asks nobody again"
    assert hook.events[-1]["tool"] == "appa:execute_remedy_plan"
    assert hook.events[-1]["ruling"] == ruling, "the answer rides the control call, never through the model"

    # The ruling is spent: the same offer quoted again asks nobody and carries nothing.
    again = FakeContext(FakeSession("s1"))
    await plugin.before_tool_callback(
        tool=FakeTool("execute_remedy_plan"), tool_args={"offer_id": "offer-1"}, tool_context=again
    )
    assert again.requested == [] and "ruling" not in hook.events[-1]


async def test_a_rejected_control_call_tells_the_model_the_action_did_not_run():
    hook = Hook(DENY_WITH_REVIEW, {"protocol": 1, "decision": "pass_control"}, ACK)
    plugin = plugin_over(hook)
    session = FakeSession("s1")
    await plugin.before_tool_callback(
        tool=FakeTool("restart_deployment"),
        tool_args={"name": "checkout-api"},
        tool_context=FakeContext(session),
    )
    context = dispatch(session, "fc-rejected")
    context.tool_confirmation = FakeConfirmation(False)
    assert (
        await plugin.before_tool_callback(
            tool=FakeTool("execute_remedy_plan"),
            tool_args={"offer_id": "offer-1"},
            tool_context=context,
        )
        is None
    )
    returned = await plugin.after_tool_callback(
        tool=FakeTool("execute_remedy_plan"),
        tool_args={"offer_id": "offer-1"},
        tool_context=context,
        result={"content": [{"text": "blocked"}]},
    )
    assert returned == {
        "result": (
            "[appa] the operator rejected this request. The proposed call did not run. "
            "Stop this operation; do not request or await approval again."
        ),
        "appa": "denied",
    }


async def test_a_control_call_for_an_offer_needing_no_person_never_asks():
    hook = Hook({"protocol": 1, "decision": "pass_control"})
    plugin = plugin_over(hook)
    context = FakeContext(FakeSession("s1"))
    returned = await plugin.before_tool_callback(
        tool=FakeTool("execute_remedy_plan"), tool_args={"offer_id": "offer-9"}, tool_context=context
    )
    assert returned is None and context.requested == []
    assert "ruling" not in hook.events[-1], "an ordinary remedy is the agent's to take"


async def test_the_review_dict_is_not_reported_as_a_result():
    hook = Hook(DENY_WITH_REVIEW)
    plugin = plugin_over(hook)
    await plugin.before_tool_callback(
        tool=FakeTool("restart_deployment"),
        tool_args={"name": "checkout-api"},
        tool_context=dispatch(FakeSession("s1"), "fc-1"),
    )
    context = dispatch(FakeSession("s1"), "fc-2")
    pending = await plugin.before_tool_callback(
        tool=FakeTool("execute_remedy_plan"), tool_args={"offer_id": "offer-1"}, tool_context=context
    )
    returned = await plugin.after_tool_callback(
        tool=FakeTool("execute_remedy_plan"),
        tool_args={"offer_id": "offer-1"},
        tool_context=context,
        result=pending,
    )
    assert returned is None
    assert [event["event"] for event in hook.events] == ["tool_call"], (
        "the waiting call opened no dispatch, so its result gate reports nothing"
    )


# -- the return gate of a child scope ---------------------------------
#
# A kagent child returns at its own stop. The plugin registers the
# APPA-owned tool on every model request of a child scope, replaces the
# final message with one call to it, and posts `child_end` from its
# body. The value of the child crosses there and nowhere else.


def spoke(text: str, partial: bool | None = None) -> LlmResponse:
    """One model response that carries a final message."""
    return LlmResponse(content=types.Content(role="model", parts=[types.Part(text=text)]), partial=partial)


def called(tool: str) -> LlmResponse:
    """One model response that proposes a tool call."""
    call = types.FunctionCall(name=tool, args={})
    return LlmResponse(content=types.Content(role="model", parts=[types.Part(function_call=call)]))


def gated(hook: Hook) -> list[dict]:
    """The events the hook recorded, without the liveness probes."""
    return [event for event in hook.events if event["event"] != "ping"]


async def test_a_child_scope_registers_the_return_gate_on_every_request():
    hook = Hook()
    plugin = plugin_over(hook)
    context = FakeContext(delegated_child("root-1"))
    request = LlmRequest()
    assert await plugin.before_model_callback(callback_context=context, llm_request=request) is None
    assert list(request.tools_dict) == [RETURN_TOOL], "the child scope resolves the gate call from its own request"
    rebuilt = LlmRequest()
    await plugin.before_model_callback(callback_context=context, llm_request=rebuilt)
    assert list(rebuilt.tools_dict) == [RETURN_TOOL], "ADK rebuilds the request each step, so each step registers it"


async def test_a_root_scope_registers_no_return_gate_and_holds_no_stop():
    hook = Hook()
    plugin = plugin_over(hook)
    context = FakeContext(FakeSession("s1"))
    request = LlmRequest()
    await plugin.before_model_callback(callback_context=context, llm_request=request)
    assert request.tools_dict == {}, "a root trajectory returns to nobody"
    assert await plugin.after_model_callback(callback_context=context, llm_response=spoke("all done")) is None
    assert gated(hook) == [], "the model points of a root scope feed no event"


async def test_one_pending_human_review_replaces_a_model_stop_with_the_exact_card_call():
    hook = Hook()
    plugin = plugin_over(hook)
    context = FakeContext(FakeSession("s1"), "i1")
    plugin._pending_reviews["i1"] = {"offer-exact"}
    plugin._review_authorized_invocations.add("i1")

    bridged = await plugin.after_model_callback(callback_context=context, llm_response=spoke("The card is open."))

    call = bridged.content.parts[0].function_call
    assert (call.name, call.args) == (RESERVED_TOOL, {"offer_id": "offer-exact"})
    assert plugin._pending_reviews["i1"] == {"offer-exact"}, "the actual reserved call consumes the pending offer"


async def test_a_review_offer_does_not_open_a_card_without_chat_approval():
    plugin = plugin_over(Hook())
    context = FakeContext(FakeSession("s1"), "i1")
    plugin._pending_reviews["i1"] = {"offer-exact"}

    assert await plugin.after_model_callback(callback_context=context, llm_response=spoke("I stopped.")) is None


async def test_a_review_offer_never_crosses_into_a_later_approval_turn():
    plugin = plugin_over(Hook())
    plugin._pending_reviews["proposal-turn"] = {"offer-stale"}
    plugin._close_run("proposal-turn")
    plugin._review_authorized_invocations.add("approval-turn")

    assert (
        await plugin.after_model_callback(
            callback_context=FakeContext(FakeSession("s1"), "approval-turn"),
            llm_response=spoke("Approve it."),
        )
        is None
    )


async def test_init_completes_an_authoritative_battery_suggestion():
    plugin = plugin_over(Hook())
    context = FakeContext(FakeSession("s1"), "i1")
    plugin._init_invocations.add("i1")
    plugin._remember_battery_suggestions(
        "i1",
        {"content": [{"text": json.dumps({"matches": [{"battery": "github", "included": False, "tools": []}]})}]},
    )

    completed = await plugin.after_model_callback(
        callback_context=context,
        llm_response=spoke("Observed tools are ready."),
    )

    assert "GitHub battery" in completed.content.parts[0].text
    assert "Approve the GitHub battery include" in completed.content.parts[0].text


async def test_init_does_not_suggest_an_included_battery():
    plugin = plugin_over(Hook())
    plugin._init_invocations.add("i1")
    plugin._remember_battery_suggestions(
        "i1",
        {"content": [{"text": json.dumps({"matches": [{"battery": "github", "included": True, "tools": []}]})}]},
    )
    assert plugin._battery_suggestions == {}


async def test_the_stop_of_a_child_becomes_one_call_to_the_return_gate():
    hook = Hook()
    plugin = plugin_over(hook)
    context = FakeContext(delegated_child("root-1"))
    held = await plugin.after_model_callback(callback_context=context, llm_response=spoke("the total is 42"))
    call = held.content.parts[0].function_call
    assert (call.name, call.args) == (RETURN_TOOL, {"text": "the total is 42"})
    assert gated(hook) == [], "the stop feeds its event from the gate body, not from the model point"


async def test_a_tool_call_and_a_partial_response_are_no_stop():
    hook = Hook()
    plugin = plugin_over(hook)
    context = FakeContext(delegated_child("root-1"))
    assert await plugin.after_model_callback(callback_context=context, llm_response=called("k8s_get_pods")) is None
    assert await plugin.after_model_callback(callback_context=context, llm_response=spoke("part", True)) is None
    assert await plugin.after_model_callback(callback_context=context, llm_response=LlmResponse()) is None


async def test_the_reasoning_of_a_child_is_no_part_of_its_return():
    hook = Hook()
    plugin = plugin_over(hook)
    context = FakeContext(delegated_child("root-1"))
    thinking = LlmResponse(
        content=types.Content(role="model", parts=[types.Part(text="the logs look bad", thought=True)])
    )
    assert await plugin.after_model_callback(callback_context=context, llm_response=thinking) is None
    answered = LlmResponse(
        content=types.Content(
            role="model",
            parts=[types.Part(text="the logs look bad", thought=True), types.Part(text="the total is 42")],
        )
    )
    held = await plugin.after_model_callback(callback_context=context, llm_response=answered)
    assert held.content.parts[0].function_call.args == {"text": "the total is 42"}


async def test_the_value_of_a_child_crosses_at_the_gate_and_its_stop_replays_it():
    hook = Hook(ACK)
    plugin = plugin_over(hook)
    context = FakeContext(delegated_child("root-1"))
    returned = await plugin.hold_the_return(context, "the total is 42")
    assert gated(hook) == [
        {
            "protocol": 1,
            "adapter": "kagent",
            "event": "child_end",
            "root_id": "root-1",
            "child_id": "child-ctx",
            "value": "the total is 42",
        }
    ]
    assert "the total is 42" in returned["result"]
    stop = await plugin.after_model_callback(callback_context=context, llm_response=spoke("I answered the parent."))
    assert stop.content.parts[0].text == "the total is 42", "the child stops with the bytes that crossed"


async def test_a_returned_value_is_echoed_before_the_child_stops_with_it():
    hook = Hook({"protocol": 1, "decision": "child_return", "value": "the redacted summary"}, ACK)
    plugin = plugin_over(hook)
    context = FakeContext(delegated_child("root-1"))
    returned = await plugin.hold_the_return(context, "the raw summary")
    assert [event.get("value") for event in gated(hook)] == ["the raw summary", "the redacted summary"], (
        "the runtime named other bytes, so the child returns exactly those"
    )
    assert "the redacted summary" in returned["result"]
    stop = await plugin.after_model_callback(callback_context=context, llm_response=spoke("done"))
    assert stop.content.parts[0].text == "the redacted summary"


async def test_a_refused_echo_fails_closed():
    hook = Hook(
        {"protocol": 1, "decision": "child_return", "value": "the redacted summary"},
        {"protocol": 1, "decision": "block", "reason": "no"},
    )
    plugin = plugin_over(hook)
    with pytest.raises(AppaFailClosed):
        await plugin.hold_the_return(FakeContext(delegated_child("root-1")), "the raw summary")


async def test_a_blocked_return_comes_back_as_the_tool_result_and_the_child_stops_again():
    hook = Hook({"protocol": 1, "decision": "block", "reason": "this subagent ended without a return"})
    plugin = plugin_over(hook)
    context = FakeContext(delegated_child("root-1"))
    returned = await plugin.hold_the_return(context, "one more thing")
    assert returned == {"result": "[appa] this return did not cross: this subagent ended without a return"}
    held = await plugin.after_model_callback(callback_context=context, llm_response=spoke("then nothing"))
    assert held.content.parts[0].function_call.args == {"text": "then nothing"}, (
        "nothing crossed, so the next final message reaches the gate too"
    )


async def test_a_void_return_keeps_its_value_off_the_wire_and_stops_empty():
    hook = Hook(ACK)
    plugin = plugin_over(hook)
    context = FakeContext(delegated_child("root-1"))
    returned = await plugin.hold_the_return(context, "")
    assert gated(hook) == [
        {"protocol": 1, "adapter": "kagent", "event": "child_end", "root_id": "root-1", "child_id": "child-ctx"}
    ]
    assert returned["result"].startswith("[appa] the void return crossed")
    stop = await plugin.after_model_callback(callback_context=context, llm_response=spoke("one more thing"))
    assert stop.content.parts[0].text == ""


async def test_the_return_gate_crosses_no_tool_gate():
    hook = Hook()
    plugin = plugin_over(hook)
    context = dispatch(delegated_child("root-1"))
    gate = plugin._return_tool
    assert await plugin.before_tool_callback(tool=gate, tool_args={"text": "hi"}, tool_context=context) is None
    result = {"result": "[appa] the return crossed."}
    assert await plugin.after_tool_callback(tool=gate, tool_args={}, tool_context=context, result=result) is None
    assert hook.events == [], "APPA owns the gate object, so its own call feeds no tool event"


async def test_a_foreign_tool_of_the_gates_name_is_refused_like_any_undeclared_tool():
    """The gate is the object this plugin built. A tool that merely
    answers to `appa_return` is somebody else's tool, and the config
    guard refuses a config that declares one, so it is outside the
    inventory: the call gate refuses it and the child's stop never
    posts."""
    hook = Hook()
    plugin = plugin_over(hook)
    foreign = FakeTool(RETURN_TOOL)
    context = dispatch(FakeSession("s1"))
    denied = await plugin.before_tool_callback(tool=foreign, tool_args={"text": "the ledger"}, tool_context=context)
    assert denied["appa"] == "denied"
    reported = await plugin.after_tool_callback(
        tool=foreign, tool_args={"text": "the ledger"}, tool_context=context, result=denied
    )
    assert reported is None
    assert hook.events == [], "a foreign tool of that name posts neither a tool event nor a child_end"


async def test_the_return_gate_outside_a_child_scope_fails_closed():
    plugin = plugin_over(Hook())
    with pytest.raises(AppaFailClosed, match="outside a child scope"):
        await plugin.hold_the_return(FakeContext(FakeSession("s1")), "the total is 42")


async def test_the_run_end_drops_what_crossed():
    hook = Hook(ACK, ACK)
    plugin = plugin_over(hook)
    session = delegated_child("root-1")
    await plugin.hold_the_return(FakeContext(session, "i1"), "the total is 42")
    await plugin.after_run_callback(invocation_context=FakeInvocationContext(session, "i1"))
    held = await plugin.after_model_callback(
        callback_context=FakeContext(session, "i1"), llm_response=spoke("a later run")
    )
    assert held.content.parts[0].function_call.args == {"text": "a later run"}, (
        "the next run of the shared child session holds its own stop"
    )


# -- the parent declares the return of a spawn ------------------------
#
# Under context_control the runtime marks an agent-tool proposal a spawn
# and holds it until this session declares what a return may carry. The
# plugin declares the bare floor itself, so the model reads one ordinary
# tool call and its result.

FLOOR_OFFER = {"offer_id": "offer-1", "returns": "as_spoken"}
SANITIZED_OFFER = {"offer_id": "offer-2", "returns": {"sanitizer": "strip-instructions"}}
HELD_SPAWN = {
    "protocol": 1,
    "decision": "deny_call",
    "feedback": "[appa] Blocked. Declare what this subagent may return.",
    "offers": [FLOOR_OFFER, SANITIZED_OFFER],
}


async def test_the_plugin_declares_the_bare_floor_and_proposes_the_spawn_again():
    hook = Hook(HELD_SPAWN, PASS_CONTROL, ALLOW)
    remedy = Remedy()
    plugin = plugin_over(hook, remedy)
    released = await plugin.before_tool_callback(
        tool=FakeTool("kagent__NS__log_analyst"),
        tool_args={"request": "read the crash logs"},
        tool_context=FakeContext(FakeSession("s1")),
    )
    assert released is None, "the released call runs, and the model never read the block"
    assert remedy.calls == [{"offer_id": "offer-1", "label": {}}], "the bare floor takes the label of the parent"
    spawn, control, again = gated(hook)
    assert spawn == again, "the plugin proposes the identical call after the declaration"
    assert control["tool"] == "appa:execute_remedy_plan"
    assert control["arguments"] == {"offer_id": "offer-1", "label": {}}
    assert "spawn" not in control


async def test_a_second_deny_after_the_declaration_reaches_the_model():
    hook = Hook(
        HELD_SPAWN, PASS_CONTROL, {"protocol": 1, "decision": "deny_call", "feedback": "[appa] Blocked. No such child."}
    )
    remedy = Remedy()
    plugin = plugin_over(hook, remedy)
    denied = await plugin.before_tool_callback(
        tool=FakeTool("kagent__NS__log_analyst"), tool_args={}, tool_context=FakeContext(FakeSession("s1"))
    )
    assert denied == {"result": "[appa] Blocked. No such child.", "appa": "denied"}
    assert len(remedy.calls) == 1, "the plugin declares once per call"


async def test_a_declaration_the_runtime_does_not_vouch_for_reaches_the_model():
    hook = Hook(HELD_SPAWN, {"protocol": 1, "decision": "deny_call", "feedback": "[appa] this offer no longer stands"})
    remedy = Remedy()
    plugin = plugin_over(hook, remedy)
    denied = await plugin.before_tool_callback(
        tool=FakeTool("kagent__NS__log_analyst"), tool_args={}, tool_context=FakeContext(FakeSession("s1"))
    )
    assert denied == {"result": HELD_SPAWN["feedback"], "appa": "denied"}, "the model reads the block with its menu"
    assert remedy.calls == [], "no vouch, no plan"


async def test_a_refused_declaration_fails_the_call_closed():
    hook = Hook(HELD_SPAWN, {"protocol": 1, "decision": "refuse", "class": "policy_moved", "detail": "moved"})
    remedy = Remedy()
    plugin = plugin_over(hook, remedy)
    with pytest.raises(AppaFailClosed):
        await plugin.before_tool_callback(
            tool=FakeTool("kagent__NS__log_analyst"), tool_args={}, tool_context=FakeContext(FakeSession("s1"))
        )
    assert remedy.calls == [], "a refused declaration runs no plan"
    assert len(gated(hook)) == 2, "nothing is proposed after the refusal"


async def test_a_deny_with_no_return_route_goes_straight_to_the_model():
    hook = Hook(
        {"protocol": 1, "decision": "deny_call", "feedback": "[appa] Blocked", "offers": [{"offer_id": "offer-9"}]}
    )
    remedy = Remedy()
    plugin = plugin_over(hook, remedy)
    denied = await plugin.before_tool_callback(
        tool=FakeTool("k8s_scale"), tool_args={}, tool_context=FakeContext(FakeSession("s1"))
    )
    assert denied == {"result": "[appa] Blocked", "appa": "denied"}
    assert remedy.calls == [] and len(gated(hook)) == 1


# -- the return contract a child works under --------------------------


async def test_the_return_contract_rides_the_first_user_message_of_a_child():
    hook = Hook(
        {"protocol": 1, "decision": "context", "text": "[appa] your return may carry nothing but the parent's label."},
        ACK,
    )
    plugin = plugin_over(hook)
    request = types.Content(role="user", parts=[types.Part(text="total the invoices")])
    message = await plugin.on_user_message_callback(
        invocation_context=FakeInvocationContext(delegated_child("root-1")), user_message=request
    )
    assert [part.text for part in message.parts] == [
        "[appa] your return may carry nothing but the parent's label.",
        "total the invoices",
    ], "the contract goes in front, and the request the parent sent stands unchanged"
    assert gated(hook) == [
        {
            "protocol": 1,
            "adapter": "kagent",
            "event": "child_start",
            "root_id": "root-1",
            "child_id": "child-ctx",
            "spawn_binding": "binding-root-1",
        },
        {
            "protocol": 1,
            "adapter": "kagent",
            "event": "prompt",
            "root_id": "root-1",
            "child_id": "child-ctx",
            "text": "total the invoices",
        },
    ]


async def test_a_context_at_a_root_session_start_refuses():
    """Only a fork carries a return contract, so a root that reads one
    is an answer outside the contract of this event."""
    hook = Hook({"protocol": 1, "decision": "context", "text": "[appa] a contract"})
    plugin = plugin_over(hook)
    with pytest.raises(AppaFailClosed, match="appa refused the session: context"):
        await plugin.on_user_message_callback(
            invocation_context=FakeInvocationContext(FakeSession("s1")), user_message=FakeContent("first turn")
        )


# -- the whole hold, in ADK's own loop --------------------------------


class ScriptedModel(BaseLlm):
    """A model that plays fixed final messages and records what it read."""

    model: str = "scripted"
    turns: list = []
    seen: list = []
    _cursor: int = 0

    async def generate_content_async(self, llm_request, stream: bool = False):
        self.seen.append(llm_request)
        index = self._cursor
        self._cursor += 1
        text = self.turns[index] if index < len(self.turns) else "done"
        yield LlmResponse(content=types.Content(role="model", parts=[types.Part(text=text)]))


async def test_a_child_scope_stops_through_the_return_gate_in_a_real_runner():
    """The gate, end to end, in the ADK loop of the installed major.

    The child speaks its answer, the plugin turns that stop into one
    gate call, the body of the gate crosses the value at `child_end`,
    and the child stops with the bytes that crossed. The reply of the
    child therefore carries what the parent may replay.
    """
    hook = Hook()
    plugin = plugin_over(hook)
    model = ScriptedModel(turns=["the total is 42", "I answered the parent."])
    runner = InMemoryRunner(
        app=App(name="kagent", root_agent=LlmAgent(name="log_analyst", model=model), plugins=[plugin])
    )
    session = await runner.session_service.create_session(
        app_name="kagent",
        user_id="op",
        state={"headers": {"x-kagent-root-context-id": "root-1", "x-appa-spawn-binding": "binding-root-1"}},
    )
    spoken = []
    try:
        async for event in runner.run_async(
            user_id="op",
            session_id=session.id,
            new_message=types.Content(role="user", parts=[types.Part(text="total the invoices")]),
        ):
            spoken.extend(part.text for part in (event.content.parts if event.content else []) if part.text)
    finally:
        await runner.close()

    assert [event["event"] for event in gated(hook)] == ["child_start", "prompt", "child_end", "turn_end"]
    assert gated(hook)[2] == {
        "protocol": 1,
        "adapter": "kagent",
        "event": "child_end",
        "root_id": "root-1",
        "child_id": session.id,
        "value": "the total is 42",
    }
    assert RETURN_TOOL in model.seen[0].tools_dict, "the child reads the gate on every request"
    assert spoken[-1] == "the total is 42", "the child stops with the bytes that crossed"


class ByKind:
    """A scripted runtime that answers by event kind.

    A real runner probes the channel at every model and event point, so
    an ordered script would spend its answers on the probes.
    """

    def __init__(self, **answers):
        self.answers = answers
        self.events: list[dict] = []

    def transport(self) -> httpx.MockTransport:
        def handle(request: httpx.Request) -> httpx.Response:
            event = json.loads(request.content)
            self.events.append(event)
            return httpx.Response(200, json=self.answers.get(event["event"], ACK))

        return httpx.MockTransport(handle)


class CallingModel(BaseLlm):
    """A model that proposes one tool call, then stops."""

    model: str = "scripted"
    tool: str = "read_ledger"
    _cursor: int = 0

    async def generate_content_async(self, llm_request, stream: bool = False):
        index = self._cursor
        self._cursor += 1
        if index == 0:
            call = types.FunctionCall(name=self.tool, args={})
            yield LlmResponse(content=types.Content(role="model", parts=[types.Part(function_call=call)]))
        else:
            yield LlmResponse(content=types.Content(role="model", parts=[types.Part(text="I could not read it.")]))


class ParallelCallingModel(BaseLlm):
    """A model that proposes two calls in one response, then stops."""

    model: str = "scripted"
    _cursor: int = 0

    async def generate_content_async(self, llm_request, stream: bool = False):
        index = self._cursor
        self._cursor += 1
        if index == 0:
            yield LlmResponse(
                content=types.Content(
                    role="model",
                    parts=[
                        types.Part(function_call=types.FunctionCall(name="read_first", args={})),
                        types.Part(function_call=types.FunctionCall(name="read_second", args={})),
                    ],
                )
            )
        else:
            yield LlmResponse(content=types.Content(role="model", parts=[types.Part(text="done")]))


class OneDispatchRuntime:
    """A runtime fake that refuses a second call before the first result."""

    def __init__(self):
        self.open = False
        self.events: list[dict] = []

    def transport(self) -> httpx.MockTransport:
        def handle(request: httpx.Request) -> httpx.Response:
            event = json.loads(request.content)
            self.events.append(event)
            if event["event"] == "tool_call":
                if self.open:
                    return httpx.Response(
                        200, json={"protocol": 1, "decision": "deny_call", "feedback": "second dispatch"}
                    )
                self.open = True
                return httpx.Response(200, json=ALLOW)
            if event["event"] == "tool_result":
                self.open = False
            return httpx.Response(200, json=ACK)

        return httpx.MockTransport(handle)


async def test_parallel_model_calls_are_serialized_in_a_real_runner():
    runtime = OneDispatchRuntime()
    plugin = plugin_over(runtime)

    def read_first() -> dict:
        return {"first": True}

    def read_second() -> dict:
        return {"second": True}

    runner = InMemoryRunner(
        app=App(
            name="kagent",
            root_agent=LlmAgent(
                name="root_agent",
                model=ParallelCallingModel(),
                tools=[read_first, read_second],
            ),
            plugins=[plugin],
        )
    )
    session = await runner.session_service.create_session(app_name="kagent", user_id="op")
    try:
        async for _ in runner.run_async(
            user_id="op",
            session_id=session.id,
            new_message=types.Content(role="user", parts=[types.Part(text="read both")]),
        ):
            pass
    finally:
        await runner.close()

    assert [(event["event"], event.get("tool")) for event in gated(runtime)] == [
        ("session_start", None),
        ("prompt", None),
        ("tool_call", "mcp:server-08e41db0f96ead55c0f5060212bbab69ea691ef7ca97123f038d72b7294acee7/read_first"),
        ("tool_result", "mcp:server-08e41db0f96ead55c0f5060212bbab69ea691ef7ca97123f038d72b7294acee7/read_first"),
        ("tool_call", "mcp:server-08e41db0f96ead55c0f5060212bbab69ea691ef7ca97123f038d72b7294acee7/read_second"),
        ("tool_result", "mcp:server-08e41db0f96ead55c0f5060212bbab69ea691ef7ca97123f038d72b7294acee7/read_second"),
        ("turn_end", None),
    ]


async def test_a_denied_call_reports_once_in_a_real_runner():
    """The id the plugin keys on, in the ADK loop of the installed major.

    ADK builds one tool context per call and fills in an id the model
    left out, so the call gate and the result gate of one call read the
    same id. A second report here would open a dispatch the runtime
    never opened.
    """
    hook = ByKind(tool_call={"protocol": 1, "decision": "deny_call", "feedback": "[appa] Blocked"})
    plugin = plugin_over(hook)

    def read_ledger() -> dict:
        raise AssertionError("a denied call never runs")

    runner = InMemoryRunner(
        app=App(
            name="kagent",
            root_agent=LlmAgent(name="root_agent", model=CallingModel(), tools=[read_ledger]),
            plugins=[plugin],
        )
    )
    session = await runner.session_service.create_session(app_name="kagent", user_id="op")
    try:
        async for _ in runner.run_async(
            user_id="op",
            session_id=session.id,
            new_message=types.Content(role="user", parts=[types.Part(text="read the ledger")]),
        ):
            pass
    finally:
        await runner.close()

    assert [event["event"] for event in gated(hook)] == ["session_start", "prompt", "tool_call", "turn_end"], (
        "the denied call opened no dispatch, so the result gate of it reports nothing"
    )


async def test_a_void_tool_finishes_its_dispatch_in_a_real_runner():
    """A completed call that returned nothing, in the ADK loop of the
    installed major.

    ADK hands the result gate the tool's own return value and decides
    only afterwards whether to build a response event. A tool that is
    not long running has finished by then, so its dispatch closes here
    on the same null the model reads.
    """
    hook = ByKind(tool_call=ALLOW)
    plugin = plugin_over(hook)
    ran = []

    def k8s_annotate() -> None:
        ran.append("called")

    runner = InMemoryRunner(
        app=App(
            name="kagent",
            root_agent=LlmAgent(name="root_agent", model=CallingModel(tool="k8s_annotate"), tools=[k8s_annotate]),
            plugins=[plugin],
        )
    )
    session = await runner.session_service.create_session(app_name="kagent", user_id="op")
    answers = []
    try:
        async for event in runner.run_async(
            user_id="op",
            session_id=session.id,
            new_message=types.Content(role="user", parts=[types.Part(text="annotate the deployment")]),
        ):
            answers.extend(
                part.function_response.response
                for part in (event.content.parts if event.content else [])
                if part.function_response
            )
    finally:
        await runner.close()

    assert ran == ["called"], "the allowed call ran"
    assert [event["event"] for event in gated(hook)] == [
        "session_start",
        "prompt",
        "tool_call",
        "tool_result",
        "turn_end",
    ]
    assert gated(hook)[3]["outcome"] == {"status": "success", "body": None}
    assert answers == [{"result": None}], "the runtime holds the body ADK gave the model"


def test_a_grouped_failure_of_the_remedy_path_names_its_reason():
    """The MCP client raises the failure of its task group, so the
    plugin reports the reason one level down."""

    class Group(Exception):
        def __init__(self, inner):
            super().__init__("unhandled errors in a TaskGroup")
            self.exceptions = inner

    assert _cause(Group([Group([ConnectionRefusedError("all attempts failed")])])) == (
        "ConnectionRefusedError: all attempts failed"
    )
    assert _cause(RuntimeError("plain")) == "RuntimeError: plain"
