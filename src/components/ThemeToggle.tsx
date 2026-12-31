import { themeName, themeToggleLabel, type Theme } from "../theme";
import Icon from "./Icon";

interface Props {
  theme: Theme;
  onToggle: () => void;
  compact?: boolean;
}

/** Workspace theme control: shows the active theme and switches on click. */
export default function ThemeToggle({ theme, onToggle, compact = false }: Props) {
  return (
    <button
      type="button"
      className={`theme-toggle${compact ? " theme-toggle-compact" : ""}`}
      onClick={onToggle}
      aria-label={themeToggleLabel(theme)}
      title={themeToggleLabel(theme)}
    >
      <Icon name={theme === "dark" ? "light_mode" : "dark_mode"} size={compact ? 15 : 16} />
      <span>{themeName(theme)}</span>
    </button>
  );
}
