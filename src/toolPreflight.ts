/**
 * Startup notice for the ffmpeg/ffprobe preflight check.
 *
 * The notice is informational only: Jobs and Models stay usable and starting a
 * job still surfaces the backend's actionable missing-tool error.
 */
import type { ToolPreflight } from "./types";

export interface ToolNotice {
  /** Headline naming the exact missing executable(s). */
  title: string;
  /** Actionable error text followed by platform install guidance. */
  detail: string;
}

/** Banner content for a preflight result, or `null` when every tool is present. */
export function formatToolNotice(preflight: ToolPreflight): ToolNotice | null {
  if (preflight.missing.length === 0) return null;
  const names = preflight.missing.join(", ");
  const title = `Missing audio tool${preflight.missing.length === 1 ? "" : "s"}: ${names}`;
  const detail = [preflight.message, preflight.guidance]
    .map((part) => (part ?? "").trim())
    .filter((part) => part !== "")
    .join(" ");
  return { title, detail };
}
