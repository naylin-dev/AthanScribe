/**
 * Small in-app navigation vocabulary shared by the shell and its views.
 *
 * AthanScribe has no URL router: the active view is local state in `App.tsx`.
 */
export type Tab = "transcribe" | "jobs" | "models" | "updates" | "about";

export const SIDEBAR_STORAGE_KEY = "athanscribe.sidebar-collapsed";

/** Parse the stored sidebar collapse flag. */
export function parseSidebarCollapsed(value: string | null | undefined): boolean {
  return value === "1" || value === "true";
}

/** Stored form of the sidebar collapse flag. */
export function sidebarCollapsedValue(collapsed: boolean): string {
  return collapsed ? "1" : "0";
}
