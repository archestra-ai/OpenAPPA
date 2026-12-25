"use client";

import { Figure } from "@/components/figures/Figure";
import { chip, ease, lerp, roundRect, seg, type Theme } from "@/components/figures/lib";
import { logoPixelData } from "@/components/Logo";

/* Opener figure: what a battery does that static rules cannot.
   Static rules only see tool names and file IDs. Before each call runs, a
   battery queries the external system's live permissions:
   1. Agent reads private board_deck -> battery asks Google Drive ("only you")
      -> call allowed, session narrows to "only you".
   2. Agent tries to update launch_plan -> battery asks Google Drive
      ("team + contractor@ext") -> blocked before private data leaks. */

const W = 900;
const H = 438;
const SCALE = 0.8;

const LOGO = logoPixelData();

const AGENT = { x: 16, y: 42, w: 236, h: 274 };
const ENGINE = { x: 318, y: 42, w: 256, h: 274 };
const PROVIDER = { x: 640, y: 42, w: 244, h: 274 };

const RAIL_Y = 178;

/* Beat 1: read private board_deck */
const B1_CALL = [0.04, 0.14] as const;
const B1_ASK = [0.16, 0.24] as const;
const B1_ANS = [0.26, 0.34] as const;
const B1_OK = [0.36, 0.43] as const;
const B1_DONE = 0.43;

/* Beat 2: try to update shared launch_plan */
const B2_CALL = [0.50, 0.60] as const;
const B2_ASK = [0.62, 0.70] as const;
const B2_ANS = [0.72, 0.80] as const;
const B2_DENY = [0.82, 0.89] as const;
const B2_DONE = 0.89;

const NOTES: { at: number; text: string; color: "warn" | "danger" | "accent" }[] = [
  { at: B1_DONE, text: "1. Battery checks Drive: only you can open board_deck -> session becomes private", color: "warn" },
  { at: B2_DONE, text: "2. Battery checks Drive: contractor@ext can open launch_plan -> edit blocked", color: "danger" },
  { at: B2_DONE + 0.03, text: "Static rules only see file IDs. A battery checks live permissions before each call.", color: "accent" },
];

function drawLogo(ctx: CanvasRenderingContext2D, th: Theme, x: number, y: number, capPx: number) {
  const s = capPx / LOGO.capHeight;
  const size = LOGO.cell * s + 0.4;
  for (const p of LOGO.pixels) {
    ctx.fillStyle = p.dim ? th.textWeak : th.textStrong;
    ctx.fillRect(x + p.x * LOGO.cell * s, y + p.y * LOGO.cell * s, size, size);
  }
}

function drawItemCard(
  ctx: CanvasRenderingContext2D,
  th: Theme,
  x: number,
  y: number,
  w: number,
  h: number,
  title: string,
  subtitle: string,
  stripe: string,
  alpha = 1,
  highlight = false,
) {
  ctx.save();
  ctx.globalAlpha = alpha;
  ctx.fillStyle = th.bgWeak;
  ctx.strokeStyle = highlight ? stripe : th.border;
  ctx.lineWidth = highlight ? 1.4 : 1;
  roundRect(ctx, x, y, w, h, 4);
  ctx.fill();
  ctx.stroke();
  ctx.fillStyle = stripe;
  ctx.fillRect(x + 1, y + 1, 3, h - 2);
  ctx.textAlign = "left";
  ctx.textBaseline = "middle";
  ctx.fillStyle = th.textStrong;
  ctx.font = `500 12px ${th.mono}`;
  ctx.fillText(title, x + 12, y + 15);
  ctx.fillStyle = highlight ? stripe : th.textWeak;
  ctx.font = `400 10.5px ${th.mono}`;
  ctx.fillText(subtitle, x + 12, y + 31);
  ctx.restore();
}

function drawRail(ctx: CanvasRenderingContext2D, x1: number, y: number, x2: number, color: string) {
  ctx.strokeStyle = color;
  ctx.lineWidth = 1;
  ctx.beginPath();
  ctx.moveTo(x1, y);
  ctx.lineTo(x2, y);
  ctx.stroke();
}

function draw(ctx: CanvasRenderingContext2D, t: number, th: Theme) {
  const font = (size: number, weight = 400) => `${weight} ${size}px ${th.mono}`;

  const asking =
    (t >= B1_ASK[0] && t <= B1_ANS[1]) || (t >= B2_ASK[0] && t <= B2_ANS[1]);
  const narrowed = t >= B1_DONE;
  const blocked = t >= B2_DONE;
  const beat2Active = t >= B2_CALL[0];

  /* Rails between panels */
  drawRail(ctx, AGENT.x + AGENT.w, RAIL_Y, ENGINE.x, blocked ? th.danger : th.borderWeak);
  drawRail(ctx, ENGINE.x + ENGINE.w, RAIL_Y, PROVIDER.x, asking ? th.accent : th.borderWeak);

  /* Left panel: Agent */
  ctx.fillStyle = th.bg;
  ctx.strokeStyle = th.border;
  ctx.lineWidth = 1;
  roundRect(ctx, AGENT.x, AGENT.y, AGENT.w, AGENT.h, 5);
  ctx.fill();
  ctx.stroke();

  ctx.textAlign = "left";
  ctx.textBaseline = "middle";
  ctx.fillStyle = th.textStrong;
  ctx.font = font(13, 500);
  ctx.fillText("Agent", AGENT.x + 14, AGENT.y + 22);
  ctx.fillStyle = th.textWeak;
  ctx.font = font(11.5);
  ctx.fillText("calls Drive & Docs MCP", AGENT.x + 14, AGENT.y + 42);

  drawItemCard(
    ctx,
    th,
    AGENT.x + 14,
    AGENT.y + 70,
    AGENT.w - 28,
    46,
    'read_file("board_deck")',
    "revenue forecast",
    th.warn,
    t >= B1_CALL[0] ? 1 : 0.4,
    t >= B1_CALL[0] && !beat2Active,
  );
  drawItemCard(
    ctx,
    th,
    AGENT.x + 14,
    AGENT.y + 130,
    AGENT.w - 28,
    46,
    'update_doc("launch_plan")',
    "paste forecast",
    th.danger,
    beat2Active ? 1 : 0.3,
    beat2Active,
  );

  ctx.fillStyle = th.textWeak;
  ctx.font = font(11);
  ctx.fillText("session label:", AGENT.x + 14, AGENT.y + 210);
  chip(
    ctx,
    AGENT.x + AGENT.w / 2,
    AGENT.y + 240,
    narrowed ? "only you (self)" : "public",
    narrowed ? th.warn : th.accent,
    narrowed ? th.warnBg : th.accentBg,
    th.mono,
  );

  /* Center panel: OpenAPPA + Battery */
  ctx.save();
  ctx.strokeStyle = blocked ? th.danger : asking ? th.accent : th.border;
  ctx.setLineDash([3, 5]);
  if (blocked || asking) {
    ctx.shadowColor = blocked ? th.danger : th.accent;
    ctx.shadowBlur = 8;
  }
  roundRect(ctx, ENGINE.x, ENGINE.y, ENGINE.w, ENGINE.h, 6);
  ctx.stroke();
  ctx.restore();

  drawLogo(ctx, th, ENGINE.x + 14, ENGINE.y + 13, 10);
  ctx.textAlign = "left";
  ctx.textBaseline = "middle";
  ctx.fillStyle = th.textStrong;
  ctx.font = font(13, 500);
  ctx.fillText("OpenAPPA + Battery", ENGINE.x + 14, ENGINE.y + 44);

  drawItemCard(
    ctx,
    th,
    ENGINE.x + 14,
    ENGINE.y + 70,
    ENGINE.w - 28,
    46,
    "appa.toml rules",
    "matches tool & compares labels",
    th.border,
    1,
  );
  drawItemCard(
    ctx,
    th,
    ENGINE.x + 14,
    ENGINE.y + 130,
    ENGINE.w - 28,
    46,
    "battery helper script",
    "queries live file permissions",
    th.accent,
    1,
    asking,
  );

  /* Decision readout at bottom of center panel */
  ctx.textAlign = "left";
  if (blocked) {
    chip(ctx, ENGINE.x + ENGINE.w / 2, ENGINE.y + 232, "team + contractor ⊄ self", th.danger, th.dangerBg, th.mono);
  } else if (narrowed) {
    chip(ctx, ENGINE.x + ENGINE.w / 2, ENGINE.y + 232, "allowed · narrowed to self", th.warn, th.warnBg, th.mono);
  } else {
    ctx.fillStyle = th.textWeak;
    ctx.font = font(11);
    ctx.fillText("waits for live lookup...", ENGINE.x + 14, ENGINE.y + 232);
  }

  /* Right panel: External system (Google Drive API) */
  ctx.save();
  ctx.fillStyle = th.bg;
  ctx.strokeStyle = asking ? th.accent : th.border;
  if (asking) {
    ctx.shadowColor = th.accent;
    ctx.shadowBlur = 8;
  }
  roundRect(ctx, PROVIDER.x, PROVIDER.y, PROVIDER.w, PROVIDER.h, 5);
  ctx.fill();
  ctx.stroke();
  ctx.restore();

  ctx.textAlign = "left";
  ctx.textBaseline = "middle";
  ctx.fillStyle = th.textStrong;
  ctx.font = font(13, 500);
  ctx.fillText("Google Drive API", PROVIDER.x + 14, PROVIDER.y + 22);
  ctx.fillStyle = th.textWeak;
  ctx.font = font(11.5);
  ctx.fillText("real sharing & groups", PROVIDER.x + 14, PROVIDER.y + 42);

  drawItemCard(
    ctx,
    th,
    PROVIDER.x + 14,
    PROVIDER.y + 70,
    PROVIDER.w - 28,
    46,
    "board_deck",
    "readers: only you",
    th.warn,
    1,
    t >= B1_ASK[1] && t <= B1_DONE,
  );
  drawItemCard(
    ctx,
    th,
    PROVIDER.x + 14,
    PROVIDER.y + 130,
    PROVIDER.w - 28,
    46,
    "launch_plan",
    "readers: team + contractor@ext",
    th.danger,
    1,
    t >= B2_ASK[1],
  );

  ctx.fillStyle = th.textWeak;
  ctx.font = font(11);
  ctx.fillText("unknown to static rules", PROVIDER.x + 14, PROVIDER.y + PROVIDER.h - 18);

  /* Beat 1 in-flight pills */
  const leftStart = AGENT.x + AGENT.w;
  const leftEnd = ENGINE.x;
  const rightStart = ENGINE.x + ENGINE.w;
  const rightEnd = PROVIDER.x;

  const f1Call = seg(t, B1_CALL[0], B1_CALL[1]);
  if (f1Call > 0 && f1Call < 1) {
    chip(ctx, lerp(leftStart, leftEnd, ease(f1Call)), RAIL_Y, "read_file", th.warn, th.warnBg, th.mono);
  }
  const f1Ask = seg(t, B1_ASK[0], B1_ASK[1]);
  if (f1Ask > 0 && f1Ask < 1) {
    chip(ctx, lerp(rightStart, rightEnd, ease(f1Ask)), RAIL_Y, "who reads?", th.textStrong, th.bg, th.mono);
  }
  const f1Ans = seg(t, B1_ANS[0], B1_ANS[1]);
  if (f1Ans > 0 && f1Ans < 1) {
    chip(ctx, lerp(rightEnd, rightStart, ease(f1Ans)), RAIL_Y, "only you", th.warn, th.warnBg, th.mono);
  }
  const f1Ok = seg(t, B1_OK[0], B1_OK[1]);
  if (f1Ok > 0 && f1Ok < 1) {
    chip(ctx, lerp(leftEnd, leftStart, ease(f1Ok)), RAIL_Y, "allow ✓", th.accent, th.accentBg, th.mono);
  }

  /* Beat 2 in-flight pills */
  const f2Call = seg(t, B2_CALL[0], B2_CALL[1]);
  if (f2Call > 0 && f2Call < 1) {
    chip(ctx, lerp(leftStart, leftEnd, ease(f2Call)), RAIL_Y, "update_doc", th.danger, th.dangerBg, th.mono);
  }
  const f2Ask = seg(t, B2_ASK[0], B2_ASK[1]);
  if (f2Ask > 0 && f2Ask < 1) {
    chip(ctx, lerp(rightStart, rightEnd, ease(f2Ask)), RAIL_Y, "who reads?", th.textStrong, th.bg, th.mono);
  }
  const f2Ans = seg(t, B2_ANS[0], B2_ANS[1]);
  if (f2Ans > 0 && f2Ans < 1) {
    chip(ctx, lerp(rightEnd, rightStart, ease(f2Ans)), RAIL_Y, "+ contractor", th.danger, th.dangerBg, th.mono);
  }
  const f2Deny = seg(t, B2_DENY[0], B2_DENY[1]);
  if (f2Deny > 0 && f2Deny < 1) {
    chip(ctx, lerp(leftEnd, leftStart, ease(f2Deny)), RAIL_Y, "block ✕", th.danger, th.dangerBg, th.mono);
  }

  /* Verdict badge centered in the left gap */
  const leftGapX = (leftStart + leftEnd) / 2;
  if (narrowed && !beat2Active) {
    ctx.save();
    ctx.fillStyle = th.accentBg;
    ctx.strokeStyle = th.accent;
    ctx.beginPath();
    ctx.arc(leftGapX, RAIL_Y, 10, 0, Math.PI * 2);
    ctx.fill();
    ctx.stroke();
    ctx.fillStyle = th.accent;
    ctx.font = font(12, 600);
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";
    ctx.fillText("✓", leftGapX, RAIL_Y + 0.5);
    ctx.restore();
  }
  if (blocked) {
    const ringF = seg(t, B2_DONE, B2_DONE + 0.08);
    if (ringF > 0 && ringF < 1) {
      ctx.save();
      ctx.globalAlpha = 1 - ringF;
      ctx.strokeStyle = th.danger;
      ctx.beginPath();
      ctx.arc(leftGapX, RAIL_Y, 10 + 18 * ringF, 0, Math.PI * 2);
      ctx.stroke();
      ctx.restore();
    }
    ctx.save();
    ctx.fillStyle = th.dangerBg;
    ctx.strokeStyle = th.danger;
    ctx.beginPath();
    ctx.arc(leftGapX, RAIL_Y, 10, 0, Math.PI * 2);
    ctx.fill();
    ctx.stroke();
    ctx.fillStyle = th.danger;
    ctx.font = font(12, 600);
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";
    ctx.fillText("✕", leftGapX, RAIL_Y + 0.5);
    ctx.restore();
  }

  /* Bottom notes */
  ctx.font = font(12);
  ctx.textAlign = "left";
  ctx.textBaseline = "middle";
  NOTES.forEach((note, i) => {
    const show = seg(t, note.at, note.at + 0.04);
    if (show <= 0) return;
    ctx.save();
    ctx.globalAlpha = ease(show);
    ctx.fillStyle = th[note.color];
    ctx.fillText(note.text, 24, 348 + i * 26);
    ctx.restore();
  });
}

function scaledDraw(ctx: CanvasRenderingContext2D, t: number, th: Theme) {
  ctx.save();
  ctx.scale(SCALE, SCALE);
  draw(ctx, t, th);
  ctx.restore();
}

export function HowBatteryWorksFigure() {
  return <Figure draw={scaledDraw} designW={W * SCALE} designH={H * SCALE} durationMs={14000} />;
}
