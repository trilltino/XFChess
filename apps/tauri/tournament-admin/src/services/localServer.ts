// A server on this PC is offered at sign-in only while one answers, so the panel opens
// on the live server and LOCAL appears for server work without a setting.
import { fetch } from "@tauri-apps/plugin-http";
import { envById } from "../config/environments";

/** True when a backend answers its health check on this PC within `timeoutMs`. */
export async function localServerRunning(timeoutMs = 800): Promise<boolean> {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), timeoutMs);
  try {
    const response = await fetch(`${envById("local").backendUrl}/health`, { signal: controller.signal });
    return response.ok;
  } catch {
    return false;
  } finally {
    clearTimeout(timer);
  }
}
