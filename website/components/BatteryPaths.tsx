import { BATTERY_PATHS } from "@/lib/directive-content";

export function BatteryPaths() {
  return (
    <div className="battery-paths" aria-label="Choose a battery path">
      {BATTERY_PATHS.map((path) => (
        <a
          key={path.href}
          href={path.href}
          className={path.featured ? "battery-path-card battery-path-featured" : "battery-path-card"}
        >
          <code>{path.location}</code>
          <strong>{path.title}</strong>
          <span>{path.note}</span>
        </a>
      ))}
    </div>
  );
}
