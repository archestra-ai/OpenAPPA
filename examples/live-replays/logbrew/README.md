# Test the LogBrew battery

The offline trace checks that an issue read makes the trajectory internal and
suspicious, and that the result then reaches the account's people but no
public destination, and a tool that requires trusted input only after review.
It also checks that issue changes, both calls of an archive, a new key, and a
test event ask the authority, and that a new key stays with the viewer. The
root uses fictional fixed audiences: the session acts for Alice, and the
account's people are Alice and Bob. Its review authority cannot expand an
audience.

```sh
appa replay \
  --config examples/live-replays/logbrew/appa.toml \
  examples/live-replays/logbrew/logbrew-battery.appa
```

`appa replay` does not execute MCP tools; it supplies simulated approvals and
empty results. The audience command is only a fixture, not a LogBrew access
resolver. `appa-runtime/tests/logbrew_policy.rs` runs this trace, and
separately checks the effects each write records and that the unlisted
`search` and `execute` tools are blocked.
