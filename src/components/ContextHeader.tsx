import type { ReactNode } from "react";

import type { Theme } from "../theme";
import ThemeToggle from "./ThemeToggle";

interface Props {
  title: string;
  /** Plain-language secondary line next to the title, or a mono version label. */
  subtitle?: string;
  monoSubtitle?: boolean;
  /** Status badge shown next to the title. */
  badge?: ReactNode;
  theme: Theme;
  onToggleTheme: () => void;
  children?: ReactNode;
}

/** Compact 48px workspace header shared by every view. */
export default function ContextHeader({
  title,
  subtitle,
  monoSubtitle = false,
  badge,
  theme,
  onToggleTheme,
  children,
}: Props) {
  return (
    <header className="context-header">
      <div className="context-title-group">
        <h1 className="context-title" title={title}>
          {title}
        </h1>
        {badge}
        {subtitle && (
          <span className={`context-sub${monoSubtitle ? " mono" : ""}`}>{subtitle}</span>
        )}
      </div>
      <div className="context-actions">
        {children}
        <ThemeToggle theme={theme} onToggle={onToggleTheme} />
      </div>
    </header>
  );
}
