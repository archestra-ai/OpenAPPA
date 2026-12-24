import GithubSlugger from "github-slugger";

import {
  BATTERY_PATHS,
  BENCHMARK_HIGHLIGHT,
  CLAUDE_POLICY_TIMING,
  CLAUDE_SESSION_CHOICE,
} from "@/lib/directive-content";
import { getAllDocs, type DocPage } from "@/lib/docs";

/* Content backing the MCP server (app/mcp/route.ts) and /llms.txt: read from
   the content/docs *.md files on every call — nothing is cached or prebaked —
   with visual directives replaced by text stand-ins and pages sliced
   into sections for targeted reads and full-text search. The docs menu is the
   catalog: only pages that appear in it (title + category frontmatter) are
   served. */

/* Text stand-ins for the :::name::: directives. Content-bearing directives
   render from the same data the site's components use
   (lib/directive-content.ts) or from the docs themselves; figures get a
   one-line description; purely decorative blocks render as nothing. An
   unknown directive also renders as nothing. */

const FIGURE_DESCRIPTIONS: Record<string, string> = {
  "battery-rule-order":
    "[Figure: root rules run first, followed by each included battery. Rules in every file run from top to bottom.]",
  "fig-battery-builder":
    "[Animated figure: the appa-battery skill inspects a taskboard MCP server (get_task, update_task, delete_board), explains the rules in plain words for your approval, writes batteries/taskboard/ (appa.toml, appa-package.toml, validations/*.appa), and verifies the rules with appa battery check --validations.]",
  "fig-battery-inputs":
    "[Figure: appa-battery combines MCP tools and schema, server code and API docs, and your inputs to generate appa.toml static contracts, live lookup and annotator scripts, and custom authority and sanitizer scripts.]",
  "fig-claude-code-hooks":
    "[Animated figure: a protected Claude Code session sends each hook event to OpenAPPA; one tool call comes back allowed, one comes back blocked with safer options.]",
  "fig-connected-agent":
    "[Animated figure: an agent connected to Jira, Salesforce, GitHub, and Granola composes a client update from all four sources.]",
  "fig-exfiltration":
    "[Animated figure: the same agent, on another run, pulls another client's call notes into the update — data exfiltration without any attacker.]",
  "fig-guardrail":
    "[Animated figure: the agent runs inside a policy boundary; labeled data crosses in, and outbound flows are checked against contracts before dispatch.]",
  "fig-how-battery-works":
    "[Animated figure: an agent reads a private board deck and tries to update a launch plan; before each call, the battery queries Google Drive live permissions, discovers an external contractor can open the launch plan, and blocks the edit before private data leaks.]",
  "fig-kagent":
    "[Animated figure: a gated kagent agent on Kubernetes sends tool calls through the ADK plugin to OpenAPPA, which answers each of the eight hook events; one call is allowed, one confidential read is denied and then authorized by the remedy the agent runs, and one destructive call waits on an operator.]",
  "fig-label-fold":
    "[Animated figure: labels fold as the agent reads — audience intersects, trust takes the minimum.]",
  "fig-negotiation":
    "[Animated figure: a blocked flow comes back with remedy plans; the agent picks one and completes the task.]",
  "fig-policy-stack":
    "[Figure: a stack of OpenAPPA policy TOML files applied to coding agents, LLM proxies, MCP gateways, MCP servers, and agents in production.]",
  "fig-remedy-plan":
    "[Animated figure: the engine enumerates remedy plans — approval, sanitization, narrowing — for a blocked call.]",
  "fig-runtime-overview":
    "[Figure: the agent harness intercepts lifecycle events via middleware, callbacks, or plugins and sends them to the OpenAPPA runtime at POST /hook. Inside the runtime, an adapter decodes the event and the policy engine evaluates security rules to return a decision. Remediation runs through the runtime MCP service.]",
  "fig-two-endings":
    "[Animated figure: two runs of the same trajectory reach the same verdict — determinism across runs.]",
};

/** The battery pages are the ones with a breadcrumb, in sidebar order. */
function batteryCatalog(docs: DocPage[]): string {
  const lines = docs
    .filter((doc) => doc.breadcrumb)
    .map((doc) => `- [${doc.breadcrumb}](${docUrl(doc.slug)}) — ${doc.description}`);
  lines.push("- [Add your own](/write-a-battery) — create and submit policy for an MCP server.");
  return lines.join("\n");
}

function directiveText(name: string, docs: DocPage[]): string {
  switch (name) {
    case "battery-catalog":
      return batteryCatalog(docs);
    case "battery-paths":
      return BATTERY_PATHS.map((path) => `- **${path.title}** (\`${path.location}\`): ${path.note}`).join("\n");
    case "benchmark-highlight":
      return [
        ...BENCHMARK_HIGHLIGHT.charts.flatMap((chart) => [
          `**${chart.title}**`,
          "",
          ...chart.rows.map((row) => `- ${row.name}: ${row.pct}%`),
          "",
        ]),
        `[${BENCHMARK_HIGHLIGHT.link.label}](${BENCHMARK_HIGHLIGHT.link.href})`,
      ].join("\n");
    case "claude-policy-timing":
      return `${CLAUDE_POLICY_TIMING.duration} ${CLAUDE_POLICY_TIMING.durationNote}. ${CLAUDE_POLICY_TIMING.lead} **${CLAUDE_POLICY_TIMING.emphasis}** ${CLAUDE_POLICY_TIMING.rest}`;
    case "claude-session-choice":
      return CLAUDE_SESSION_CHOICE.map((option) => `- \`${option.command}\` — ${option.title}. ${option.note}`).join("\n");
    default:
      return FIGURE_DESCRIPTIONS[name] ?? "";
  }
}

function stripDirectives(markdown: string, docs: DocPage[]): string {
  return markdown.replace(/^:::([a-z0-9-]+):::$/gm, (_, name: string) => directiveText(name, docs));
}

export interface DocSection {
  /** GitHub-style anchor of the `##`/`###` heading, e.g. "labels-only-move-one-way". */
  anchor: string;
  heading: string;
  /** Markdown of the section body, heading included. */
  markdown: string;
}

export interface McpDoc {
  slug: string;
  title: string;
  description: string;
  category: string;
  url: string;
  markdown: string;
  sections: DocSection[];
}

function docUrl(slug: string): string {
  return slug === "index" ? "/" : `/${slug}`;
}

function splitSections(markdown: string): { intro: string; sections: DocSection[] } {
  const slugger = new GithubSlugger();
  const lines = markdown.split("\n");
  const sections: DocSection[] = [];
  let intro: string[] = [];
  let current: { heading: string; anchor: string; lines: string[] } | null = null;
  let inCode = false;

  for (const line of lines) {
    if (line.trimStart().startsWith("```")) inCode = !inCode;
    const match = !inCode && line.match(/^(##|###)\s+(.*)$/);
    if (match) {
      if (current) sections.push({ anchor: current.anchor, heading: current.heading, markdown: current.lines.join("\n").trim() });
      const heading = match[2].trim();
      current = { heading, anchor: slugger.slug(heading), lines: [line] };
    } else if (current) {
      current.lines.push(line);
    } else {
      intro.push(line);
    }
  }
  if (current) sections.push({ anchor: current.anchor, heading: current.heading, markdown: current.lines.join("\n").trim() });
  return { intro: intro.join("\n").trim(), sections };
}

export function getMcpDocs(): McpDoc[] {
  const docs = getAllDocs().filter((doc: DocPage) => Boolean(doc.title) && Boolean(doc.category));
  return docs.map((doc: DocPage) => {
    const markdown =
      stripDirectives(doc.content, docs).trim() || "*This page is under construction; its content has not been written yet.*";
    const { sections } = splitSections(markdown);
    return {
      slug: doc.slug,
      title: doc.title,
      description: doc.description,
      category: doc.category,
      url: docUrl(doc.slug),
      markdown,
      sections,
    };
  });
}

export function getMcpDoc(slug: string): McpDoc | undefined {
  return getMcpDocs().find((d) => d.slug === slug);
}

/* ——— full-text search ——— */

export interface McpSearchHit {
  slug: string;
  title: string;
  anchor: string | null;
  heading: string | null;
  snippet: string;
}

function snippetAround(text: string, index: number, radius = 220): string {
  const start = Math.max(0, index - radius);
  const end = Math.min(text.length, index + radius);
  return `${start > 0 ? "…" : ""}${text.slice(start, end).replace(/\s+/g, " ").trim()}${end < text.length ? "…" : ""}`;
}

export function searchMcpDocs(query: string, limit = 10): McpSearchHit[] {
  const terms = query
    .toLowerCase()
    .split(/\s+/)
    .filter((t) => t.length > 1);
  if (terms.length === 0) return [];

  const hits: (McpSearchHit & { score: number })[] = [];
  for (const doc of getMcpDocs()) {
    const units: { anchor: string | null; heading: string | null; text: string }[] = [
      { anchor: null, heading: null, text: doc.markdown },
    ];
    for (const s of doc.sections) units.push({ anchor: s.anchor, heading: s.heading, text: s.markdown });

    for (const unit of units) {
      const lower = unit.text.toLowerCase();
      let score = 0;
      let firstIndex = -1;
      for (const term of terms) {
        const idx = lower.indexOf(term);
        if (idx === -1) {
          score = 0;
          break;
        }
        score += 1 + (unit.heading?.toLowerCase().includes(term) ? 2 : 0);
        if (firstIndex === -1 || idx < firstIndex) firstIndex = idx;
      }
      // whole-doc units only count when no section matched better; sections are preferred
      if (score > 0) {
        hits.push({
          slug: doc.slug,
          title: doc.title,
          anchor: unit.anchor,
          heading: unit.heading,
          snippet: snippetAround(unit.text, firstIndex),
          score: score + (unit.anchor ? 1 : 0),
        });
      }
    }
  }

  hits.sort((a, b) => b.score - a.score);
  // Drop a doc-level hit when one of its sections also matched.
  const seenDocWithSection = new Set(hits.filter((h) => h.anchor).map((h) => h.slug));
  return hits
    .filter((h) => h.anchor !== null || !seenDocWithSection.has(h.slug))
    .slice(0, limit)
    .map(({ score: _score, ...hit }) => hit);
}
