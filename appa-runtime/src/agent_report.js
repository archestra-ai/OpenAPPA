// clappa supplies the deployed hook command. Keep report text off the command line.
async function report($, event, next) {
  const session_id = await $.session.id();
  async function submit(text) {
    const result = await $.process.run(hook, {
      stdin: JSON.stringify({
        hook_event_name: "AppaAgentReport",
        session_id,
        agent_id: event.agentId,
        last_assistant_message: text,
      }),
    });
    if (result.exitCode !== 0 || result.isStdoutTruncated) throw Error("No APPA decision");
    return JSON.parse(result.stdout);
  }

  // A return contract covers only this child's parent.
  let text = event.text;
  if (text && !event.copiedTo?.length) {
    let answer = await submit(text);
    // A sanitizer can stage a replacement. Only its exact echo can cross.
    if (answer.decision === "child_return" && typeof answer.value === "string") {
      text = answer.value;
      answer = await submit(text);
    }
    if (answer.decision === "ack") return next({ ...event, text });
  }
  await submit("");
  return { consumed: "APPA withheld this subagent's return." };
}

export function register(on) {
  // Claude Code skips a throwing handler unless the handler supplies a fallback.
  on("agent.report", report).catch(() => ({ consumed: "APPA could not verify this subagent's return." }));
}
