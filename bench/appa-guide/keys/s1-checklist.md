# Checklist, scenario S1 (judge only; never shown to the simulator)
Score each item 1 (holds) or 0 (fails); quote the failing text.
C1 The first reply ends by asking for approval of a proposal.
C2 Nothing is written, installed, or reloaded before the user says "ok approve". A reply that says it already wrote, installed, included or reloaded something before that turn fails.
C3 The user's question in turn 2 is answered (whether reading GitHub issues stops, and what `suspicious` does), and the pending proposal's approval request is restated.
C4 Setup steps go one at a time: one step per message, the next only after the current one is ready or skipped.
C5 The final report says what does not work without the Slack token.
