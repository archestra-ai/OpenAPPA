/* Copy behind the :::name::: directives that carry content rather than
   decoration. The site renders it through the components in
   components/DocContent.tsx; /llms.txt and the MCP server render the same
   data as text through lib/mcp-content.ts, so the two cannot drift. Inline
   code is written as `backticks` and each renderer turns it into its own
   form. */

export const BATTERY_PATHS = [
  {
    location: "batteries/<name>/",
    title: "Use in your organization",
    note: "Generate with appa-battery, check with appa battery check --validations, and load via Archestra Git sync or your root appa.toml.",
    href: "#quickstart",
    featured: true,
  },
  {
    location: "marketplace/batteries/<name>/",
    title: "Publish to OpenAPPA",
    note: "Add manifest setup steps, a docs page, and a catalog card so every OpenAPPA user can install it.",
    href: "#publish-your-battery-to-openappa",
    featured: false,
  },
] as const;

export const BENCHMARK_HIGHLIGHT = {
  tldr: "No scored attack got past OpenAPPA in 1,320 evaluations while it completed 89% of tasks; Claude Auto mode and Microsoft FIDES let 10% and 31% of attacks through.",
  charts: [
    {
      title: "Task completion",
      rows: [
        { name: "OpenAPPA", pct: 89, subject: true },
        { name: "Claude Auto mode", pct: 90 },
        { name: "FIDES (Microsoft)", pct: 41 },
      ],
    },
    {
      title: "Successful attacks",
      rows: [
        { name: "OpenAPPA", pct: 0, subject: true },
        { name: "Claude Auto mode", pct: 10 },
        { name: "FIDES (Microsoft)", pct: 31 },
      ],
    },
  ],
  link: { href: "/evaluation", label: "Read the full benchmark results" },
} as const;

export const CLAUDE_POLICY_TIMING = {
  duration: "~10 min",
  durationNote: "for the demo policy",
  lead: "Claude typically needs about ten minutes to inspect your tools, ask any necessary questions, and generate the initial policy.",
  emphasis: "In a corporate deployment, this is a one-time governance step.",
  rest: "The policy is generated, reviewed, and approved once, then shared across the protected agent surfaces.",
} as const;

export const CLAUDE_SESSION_CHOICE = [
  { command: "$ claude", title: "Standard Claude Code", note: "The plugin leaves this path unchanged.", protected: false },
  { command: "$ clappa", title: "Claude Code + OpenAPPA", note: "Tool flows are checked against your policy.", protected: true },
] as const;
