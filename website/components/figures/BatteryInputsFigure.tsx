/* Static SVG figure matching PolicyStackFigure's styling: shows the three
   inputs appa-battery reads (MCP tools & schema, server code & API docs, and
   your inputs) and what it generates from them. */

const INPUTS = [
  { title: "MCP tools & schema", sub: "args, outputs, side effects" },
  { title: "Server code & API docs", sub: "visibility, readers, authors" },
  { title: "Your inputs", sub: "limits, redactions, overrides" },
];

const OUTPUTS = [
  { title: "appa.toml", sub: "static tool contracts" },
  { title: "lookups & annotators", sub: "live API permissions & trust" },
  { title: "authorities & sanitizers", sub: "custom approvals & scrubbing" },
];

const IN_X = 16;
const BOX_W = 248;
const BOX_H = 54;
const GAP = 16;
const Y0 = 24;

const MID_X = 308;
const MID_W = 104;
const MID_Y = 74;
const MID_H = 98;

const OUT_X = 456;

export function BatteryInputsFigure() {
  const rowMid = (i: number) => Y0 + i * (BOX_H + GAP) + BOX_H / 2;
  const midCenterY = MID_Y + MID_H / 2;

  return (
    <div className="battery-figure">
      <svg
        viewBox="0 0 720 244"
        role="img"
        aria-label="appa-battery combines MCP tools and schema, server code and API docs, and your inputs to generate appa.toml rules, lookup and annotator scripts, and authority and sanitizer scripts."
      >
        <defs>
          <marker
            id="bif-arrow"
            viewBox="0 0 8 8"
            refX="7"
            refY="4"
            markerWidth="6"
            markerHeight="6"
            orient="auto-start-reverse"
          >
            <path d="M 0 0 L 8 4 L 0 8 z" fill="var(--icon)" />
          </marker>
          <marker
            id="bif-arrow-accent"
            viewBox="0 0 8 8"
            refX="7"
            refY="4"
            markerWidth="6"
            markerHeight="6"
            orient="auto-start-reverse"
          >
            <path d="M 0 0 L 8 4 L 0 8 z" fill="var(--accent)" />
          </marker>
        </defs>

        {/* Left connectors: inputs -> appa-battery */}
        {INPUTS.map((_, i) => (
          <path
            key={`in-${i}`}
            d={`M ${IN_X + BOX_W + 2} ${rowMid(i)} C ${IN_X + BOX_W + 24} ${rowMid(i)}, ${MID_X - 24} ${midCenterY}, ${MID_X - 6} ${midCenterY}`}
            fill="none"
            stroke="var(--icon)"
            strokeWidth="1.2"
            opacity="0.7"
            markerEnd="url(#bif-arrow)"
          />
        ))}

        {/* Right connectors: appa-battery -> outputs */}
        {OUTPUTS.map((_, i) => (
          <path
            key={`out-${i}`}
            d={`M ${MID_X + MID_W + 2} ${midCenterY} C ${MID_X + MID_W + 24} ${midCenterY}, ${OUT_X - 24} ${rowMid(i)}, ${OUT_X - 6} ${rowMid(i)}`}
            fill="none"
            stroke="var(--accent)"
            strokeWidth="1.2"
            opacity="0.85"
            markerEnd="url(#bif-arrow-accent)"
          />
        ))}

        {/* Left column: inputs */}
        {INPUTS.map((item, i) => {
          const y = Y0 + i * (BOX_H + GAP);
          return (
            <g key={item.title}>
              <rect
                x={IN_X}
                y={y}
                width={BOX_W}
                height={BOX_H}
                rx="7"
                fill="var(--bg)"
                stroke="var(--border)"
                strokeWidth="1.1"
              />
              <text
                x={IN_X + 14}
                y={y + 22}
                fontFamily="var(--font-mono)"
                fontSize="12.5"
                fontWeight="600"
                fill="var(--text-strong)"
              >
                {item.title}
              </text>
              <text x={IN_X + 14} y={y + 40} fontFamily="var(--font-mono)" fontSize="11" fill="var(--text-weak)">
                {item.sub}
              </text>
            </g>
          );
        })}

        {/* Center node: appa-battery */}
        <g>
          <rect
            x={MID_X}
            y={MID_Y}
            width={MID_W}
            height={MID_H}
            rx="8"
            fill="var(--accent-bg)"
            stroke="var(--accent-border)"
            strokeWidth="1.3"
          />
          <text
            x={MID_X + MID_W / 2}
            y={midCenterY - 7}
            textAnchor="middle"
            fontFamily="var(--font-mono)"
            fontSize="12"
            fontWeight="600"
            fill="var(--accent)"
          >
            appa-battery
          </text>
          <text
            x={MID_X + MID_W / 2}
            y={midCenterY + 13}
            textAnchor="middle"
            fontFamily="var(--font-mono)"
            fontSize="10.5"
            fill="var(--text-weak)"
          >
            skill
          </text>
        </g>

        {/* Right column: generated outputs */}
        {OUTPUTS.map((item, i) => {
          const y = Y0 + i * (BOX_H + GAP);
          return (
            <g key={item.title}>
              <rect
                x={OUT_X}
                y={y}
                width={BOX_W}
                height={BOX_H}
                rx="7"
                fill="var(--bg-weak)"
                stroke="var(--border-weak)"
                strokeWidth="1.1"
              />
              <text
                x={OUT_X + 14}
                y={y + 22}
                fontFamily="var(--font-mono)"
                fontSize="12.5"
                fontWeight="600"
                fill="var(--text-strong)"
              >
                {item.title}
              </text>
              <text x={OUT_X + 14} y={y + 40} fontFamily="var(--font-mono)" fontSize="11" fill="var(--text-weak)">
                {item.sub}
              </text>
            </g>
          );
        })}
      </svg>
    </div>
  );
}
