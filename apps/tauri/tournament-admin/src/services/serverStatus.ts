// The header's one status light: green only when the server answers, says it is healthy,
// and its background jobs (settlement, tournament scheduler, prize payouts) are ticking.

export type LightColor = "green" | "yellow" | "red";

export interface ServerLight {
  color: LightColor;
  label: string;
  /** What lies behind the colour, for the tooltip. */
  detail: string;
}

export interface WorkerStatus {
  status: string;
}

export interface ServerCheck {
  /** /health answered at all. */
  reachable: boolean;
  /** /health said "ok". */
  healthy: boolean;
  /** /admin/tasks/status, or null when it could not be read. */
  workers: Record<string, WorkerStatus> | null;
}

const jobName = (key: string) => key.replace(/_/g, " ");

export function serverLight(check: ServerCheck): ServerLight {
  if (!check.reachable) {
    return { color: "red", label: "Disconnected", detail: "The server is not answering." };
  }
  if (!check.healthy) {
    return { color: "red", label: "Server unhealthy", detail: "The server answers but reports a problem." };
  }
  if (!check.workers) {
    return { color: "yellow", label: "Connected", detail: "Connected, but the background jobs' status could not be read." };
  }
  const entries = Object.entries(check.workers);
  const stalled = entries.filter(([, worker]) => worker.status === "stale").map(([key]) => jobName(key));
  if (stalled.length > 0) {
    return { color: "yellow", label: "Jobs stalled", detail: `Not ticking: ${stalled.join(", ")}.` };
  }
  const starting = entries.filter(([, worker]) => worker.status !== "ok").map(([key]) => jobName(key));
  if (starting.length > 0) {
    return { color: "yellow", label: "Starting", detail: `Not run yet: ${starting.join(", ")}.` };
  }
  return { color: "green", label: "Running", detail: "Connected; settlement, scheduler and payouts are all ticking." };
}

export const LIGHT_HEX: Record<LightColor, string> = {
  green: "#4ade80",
  yellow: "#facc15",
  red: "#ef4444",
};
