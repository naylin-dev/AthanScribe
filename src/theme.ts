/**
 * Light/dark theme selection persisted in localStorage.
 *
 * The dark "Inkwell Studio" palette remains the default; "Warm Ivory" is the
 * light theme. A stored choice wins over the OS preference.
 */
export type Theme = "dark" | "light";

export const THEME_STORAGE_KEY = "athanscribe.theme";

/** Parse a stored theme value, returning `null` for unknown or empty values. */
export function parseTheme(value: string | null | undefined): Theme | null {
  return value === "dark" || value === "light" ? value : null;
}

/** Pick the startup theme from a stored value and the OS preference. */
export function initialTheme(
  stored: string | null | undefined,
  prefersLight: boolean,
): Theme {
  return parseTheme(stored) ?? (prefersLight ? "light" : "dark");
}

/** The theme to switch to when the toggle is pressed. */
export function nextTheme(theme: Theme): Theme {
  return theme === "light" ? "dark" : "light";
}

/** Accessible label for the theme toggle button. */
export function themeToggleLabel(theme: Theme): string {
  return theme === "light" ? "Switch to dark theme" : "Switch to light theme";
}

/** Short visible label on the theme toggle button. */
export function themeToggleText(theme: Theme): string {
  return theme === "light" ? "Dark" : "Light";
}

/** Name of the active theme as shown on the workspace theme toggle. */
export function themeName(theme: Theme): string {
  return theme === "light" ? "Warm Ivory" : "Inkwell Studio";
}
