"use client";

import { Figure } from "@/components/figures/Figure";
import { chip, ease, lerp, roundRect, seg, type Theme } from "@/components/figures/lib";
import { logoPixelData } from "@/components/Logo";

/* Concrete workflow figure based on integrations/appa-battery/examples/taskboard
   and appa-runtime/src/battery_check.rs:
   1. The coding agent reads the MCP server's tools and explains proposed rules
      in plain words before writing any files.
   2. After approval, it writes batteries/taskboard/ (appa.toml, appa-package.toml,
      validations/*.appa).
   3. appa battery check --validations replays a trace (get_task -> update_task
      on the public roadmap -> deny) without a running deployment. */

const W = 900;
const H = 430;
const SCALE = 0.8;

const LOGO = logoPixelData();

const SERVER = { x: 16, y: 42, w: 236, h: 274 };
const SKILL = { x: 318, y: 42, w: 256, h: 274 };
const BATTERY = { x: 640, y: 42, w: 244, h: 274 };

const TOOLS = [
  { name: "get_task", note: "internal task", color: "warn" as const },
  { name: "update_task", note: "public roadmap", color: "danger" as const },
  { name: "delete_board", note: "irreversible", color: "info" as const },
];

const SKILL_STEPS = [
  "1. Read tools & code",
  "2. Explain rules & wait",
  "3. Write battery files",
  "4. appa battery check",
];

const FILES = [
  { name: "appa.toml", note: "tool contracts" },
  { name: "appa-package.toml", note: "manifest & targets" },
  { name: "validations/*.appa", note: "replay traces" },
];

const RAIL_Y = 178;

/* Beat boundaries */
const B1_IN = [0.04, 0.16] as const;
const B1_APPROVE = 0.24;
const B2_WRITE = [0.36, 0.50] as const;
const B2_DONE = 0.52;
const B3_SEND = [0.64, 0.76] as const;
const B3_BACK = [0.78, 0.88] as const;
const B3_DONE = 0.89;

const NOTES: { at: number; text: string; color: "textStrong" | "warn" | "accent" }[] = [
  { at: B1_APPROVE, text: "1. Agent explains rules in plain words and waits for your approval", color: "textStrong" },
  { at: B2_DONE, text: "2. Writes contracts, manifest, helper scripts, and replay validations", color: "warn" },
  { at: B3_DONE, text: "✓ appa battery check --validations proves get_task -> roadmap is denied", color: "accent" },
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
) {
  ctx.save();
  ctx.globalAlpha = alpha;
  ctx.fillStyle = th.bgWeak;
  ctx.strokeStyle = th.border;
  ctx.lineWidth = 1;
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
  ctx.fillStyle = th.textWeak;
  ctx.font = `400 10.5px ${th.mono}`;
  ctx.fillText(subtitle, x + 12, y + 31);
  ctx.restore();
}

function drawArrow(ctx: CanvasRenderingContext2D, x1: number, y: number, x2: number, color: string) {
  ctx.strokeStyle = color;
  ctx.fillStyle = color;
  ctx.lineWidth = 1;
  ctx.beginPath();
  ctx.moveTo(x1, y);
  ctx.lineTo(x2 - 6, y);
  ctx.stroke();
  ctx.beginPath();
  ctx.moveTo(x2, y);
  ctx.lineTo(x2 - 6, y - 3.5);
  ctx.lineTo(x2 - 6, y + 3.5);
  ctx.closePath();
  ctx.fill();
}

function draw(ctx: CanvasRenderingContext2D, t: number, th: Theme) {
  const font = (size: number, weight = 400) => `${weight} ${size}px ${th.mono}`;

  const verified = t >= B3_DONE;
  const written = t >= B2_DONE;
  const activeStep =
    t >= B3_SEND[0] ? 3 : t >= B2_WRITE[0] ? 2 : t >= B1_APPROVE - 0.04 ? 1 : t >= B1_IN[0] ? 0 : -1;

  /* Connectors between the three panels */
  drawArrow(ctx, SERVER.x + SERVER.w, RAIL_Y, SKILL.x, t >= B1_IN[0] ? th.border : th.borderWeak);
  drawArrow(
    ctx,
    SKILL.x + SKILL.w,
    RAIL_Y,
    BATTERY.x,
    verified ? th.accent : written ? th.border : th.borderWeak,
  );

  /* Left panel: Your MCP server */
  ctx.fillStyle = th.bg;
  ctx.strokeStyle = th.border;
  ctx.lineWidth = 1;
  roundRect(ctx, SERVER.x, SERVER.y, SERVER.w, SERVER.h, 5);
  ctx.fill();
  ctx.stroke();

  ctx.textAlign = "left";
  ctx.textBaseline = "middle";
  ctx.fillStyle = th.textStrong;
  ctx.font = font(13, 500);
  ctx.fillText("Your MCP server", SERVER.x + 14, SERVER.y + 22);
  ctx.fillStyle = th.textWeak;
  ctx.font = font(11.5);
  ctx.fillText("taskboard (code or docs)", SERVER.x + 14, SERVER.y + 42);

  TOOLS.forEach((tool, i) => {
    const y = SERVER.y + 70 + i * 54;
    drawItemCard(ctx, th, SERVER.x + 14, y, SERVER.w - 28, 44, tool.name, tool.note, th[tool.color]);
  });
  ctx.fillStyle = th.textWeak;
  ctx.font = font(11);
  ctx.fillText("no rules yet", SERVER.x + 14, SERVER.y + SERVER.h - 18);

  /* Center panel: appa-battery skill */
  ctx.save();
  ctx.strokeStyle = verified ? th.accent : activeStep >= 0 ? th.warn : th.border;
  ctx.setLineDash([3, 5]);
  if (activeStep >= 0 && !verified) {
    ctx.shadowColor = th.warn;
    ctx.shadowBlur = 6;
  }
  roundRect(ctx, SKILL.x, SKILL.y, SKILL.w, SKILL.h, 6);
  ctx.stroke();
  ctx.restore();

  ctx.fillStyle = th.textStrong;
  ctx.font = font(13, 500);
  ctx.fillText("appa-battery skill", SKILL.x + 14, SKILL.y + 22);
  ctx.fillStyle = th.textWeak;
  ctx.font = font(11.5);
  ctx.fillText("coding agent · no keys read", SKILL.x + 14, SKILL.y + 42);

  SKILL_STEPS.forEach((label, i) => {
    const y = SKILL.y + 78 + i * 38;
    const isCurrent = i === activeStep;
    const isDone = i < activeStep || verified;
    ctx.fillStyle = isDone ? th.accent : isCurrent ? th.warn : th.textWeak;
    ctx.font = font(12, isCurrent || isDone ? 600 : 400);
    ctx.fillText(isDone ? `✓ ${label.slice(3)}` : label, SKILL.x + 14, y);
  });

  /* Beat 1 approval chip inside the skill panel */
  const approvePop = ease(seg(t, B1_APPROVE, B1_APPROVE + 0.06));
  if (approvePop > 0) {
    ctx.save();
    ctx.globalAlpha = approvePop;
    chip(ctx, SKILL.x + SKILL.w / 2, SKILL.y + SKILL.h - 26, "rules approved by you ✓", th.accent, th.accentBg, th.mono);
    ctx.restore();
  }

  /* Right panel: Generated battery folder */
  ctx.save();
  if (verified) {
    ctx.shadowColor = th.accent;
    ctx.shadowBlur = 10;
    ctx.strokeStyle = th.accent;
  } else {
    ctx.strokeStyle = written ? th.border : th.borderWeak;
  }
  ctx.fillStyle = th.bg;
  roundRect(ctx, BATTERY.x, BATTERY.y, BATTERY.w, BATTERY.h, 5);
  ctx.fill();
  ctx.stroke();
  ctx.restore();

  drawLogo(ctx, th, BATTERY.x + 14, BATTERY.y + 13, 10);
  ctx.textAlign = "left";
  ctx.textBaseline = "middle";
  ctx.fillStyle = th.textStrong;
  ctx.font = font(13, 500);
  ctx.fillText("batteries/taskboard/", BATTERY.x + 14, BATTERY.y + 44);

  FILES.forEach((file, i) => {
    const y = BATTERY.y + 68 + i * 54;
    const alpha = written ? 1 : 0.28;
    const stripe = verified ? th.accent : written ? th.warn : th.borderWeak;
    drawItemCard(ctx, th, BATTERY.x + 14, y, BATTERY.w - 28, 44, file.name, file.note, stripe, alpha);
  });

  ctx.textAlign = "left";
  ctx.fillStyle = verified ? th.accent : th.textWeak;
  ctx.font = font(11, verified ? 600 : 400);
  ctx.fillText(
    verified ? "ready for OpenAPPA or Archestra" : "waiting for generation",
    BATTERY.x + 14,
    BATTERY.y + BATTERY.h - 18,
  );

  /* In-flight chips along the rail */
  const f1 = seg(t, B1_IN[0], B1_IN[1]);
  if (f1 > 0 && f1 < 1) {
    chip(
      ctx,
      lerp(SERVER.x + SERVER.w - 20, SKILL.x + 30, ease(f1)),
      RAIL_Y,
      `${TOOLS.length} tools`,
      th.textStrong,
      th.bg,
      th.mono,
    );
  }

  const f2 = seg(t, B2_WRITE[0], B2_WRITE[1]);
  if (f2 > 0 && f2 < 1) {
    chip(
      ctx,
      lerp(SKILL.x + SKILL.w - 10, BATTERY.x + 20, ease(f2)),
      RAIL_Y,
      "appa.toml + traces",
      th.warn,
      th.warnBg,
      th.mono,
    );
  }

  const f3 = seg(t, B3_SEND[0], B3_SEND[1]);
  if (f3 > 0 && f3 < 1) {
    chip(
      ctx,
      lerp(SKILL.x + SKILL.w - 10, BATTERY.x + 20, ease(f3)),
      RAIL_Y,
      "replay trace",
      th.textStrong,
      th.bg,
      th.mono,
    );
  }

  const f4 = seg(t, B3_BACK[0], B3_BACK[1]);
  if (f4 > 0 && f4 < 1) {
    chip(
      ctx,
      lerp(BATTERY.x + 20, SKILL.x + SKILL.w - 10, ease(f4)),
      RAIL_Y,
      "3/3 ok ✓",
      th.accent,
      th.accentBg,
      th.mono,
    );
  }

  /* Verified badge centered on the right connector gap */
  const badgeX = (SKILL.x + SKILL.w + BATTERY.x) / 2;
  if (verified) {
    const ringF = seg(t, B3_DONE, B3_DONE + 0.08);
    if (ringF > 0 && ringF < 1) {
      ctx.save();
      ctx.globalAlpha = 1 - ringF;
      ctx.strokeStyle = th.accent;
      ctx.beginPath();
      ctx.arc(badgeX, RAIL_Y, 10 + 18 * ringF, 0, Math.PI * 2);
      ctx.stroke();
      ctx.restore();
    }
    ctx.save();
    ctx.fillStyle = th.accentBg;
    ctx.strokeStyle = th.accent;
    ctx.beginPath();
    ctx.arc(badgeX, RAIL_Y, 10, 0, Math.PI * 2);
    ctx.fill();
    ctx.stroke();
    ctx.fillStyle = th.accent;
    ctx.font = font(12, 600);
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";
    ctx.fillText("✓", badgeX, RAIL_Y + 0.5);
    ctx.restore();
  }

  /* Bottom notes: pinned left alignment after chip() calls */
  ctx.font = font(12);
  ctx.textAlign = "left";
  ctx.textBaseline = "middle";
  NOTES.forEach((note, i) => {
    const show = seg(t, note.at, note.at + 0.05);
    if (show <= 0) return;
    ctx.save();
    ctx.globalAlpha = ease(show);
    ctx.fillStyle = th[note.color];
    ctx.fillText(note.text, 24, 348 + i * 24);
    ctx.restore();
  });
}

function scaledDraw(ctx: CanvasRenderingContext2D, t: number, th: Theme) {
  ctx.save();
  ctx.scale(SCALE, SCALE);
  draw(ctx, t, th);
  ctx.restore();
}

export function BatteryBuilderFigure() {
  return <Figure draw={scaledDraw} designW={W * SCALE} designH={H * SCALE} durationMs={14000} />;
}
