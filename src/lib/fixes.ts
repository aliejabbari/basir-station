import type { Action, Snapshot, Warning } from "./types";

/** The one-click fix for a warning, when the station knows a safe one. */
export function fixFor(w: Warning, s: Snapshot): Action | null {
  const build = s.active?.unit_build;
  switch (w.code) {
    case "build.no_viz_missing":
      return build ? { kind: "add_no_viz", build } : null;
    case "clock.reset":
    case "clock.skew":
      return { kind: "set_clock" };
    case "power.mode": {
      const best = s.report.health?.power_mode.modes.find((m) => m.name.includes("MAXN"))?.name;
      return best ? { kind: "set_power_mode", mode: best } : null;
    }
    case "service.legacy_agent":
      return { kind: "disable_legacy_agent" };
    case "service.failed":
    case "service.restart_loop":
    case "service.stopped":
    case "proc.build_mismatch":
    case "proc.config_changed":
    case "proc.exe_replaced":
      return { kind: "service", unit: "basir-hil.service", op: w.code === "service.stopped" ? "start" : "restart" };
    case "service.bridge_down":
    case "config.ui_pty_missing":
      return { kind: "service", unit: "basir-bridge.service", op: "restart" };
    default:
      return null;
  }
}
