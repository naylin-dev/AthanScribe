import type { Tab } from "../navigation";
import Icon from "./Icon";

export interface SidebarStatus {
  icon: string;
  text: string;
  tone?: "ok" | "warn" | "accent";
}

interface Props {
  tab: Tab;
  onTab: (tab: Tab) => void;
  collapsed: boolean;
  onToggleCollapsed: () => void;
  /** Completion percentage of the running job, shown next to Transcribe. */
  runningPercent: number | null;
  /** Short version label for the Updates badge when a release is ready. */
  updateBadgeLabel: string | null;
  status: SidebarStatus;
}

interface NavItem {
  tab: Tab;
  label: string;
  icon: string;
}

const PRIMARY_ITEMS: NavItem[] = [
  { tab: "transcribe", label: "Transcribe", icon: "graphic_eq" },
  { tab: "jobs", label: "Jobs", icon: "history" },
  { tab: "models", label: "Models", icon: "memory" },
];

const SECONDARY_ITEMS: NavItem[] = [
  { tab: "updates", label: "Updates", icon: "system_update_alt" },
  { tab: "about", label: "About & environment", icon: "info" },
];

export default function Sidebar({
  tab,
  onTab,
  collapsed,
  onToggleCollapsed,
  runningPercent,
  updateBadgeLabel,
  status,
}: Props) {
  const renderItem = (item: NavItem) => {
    const active = tab === item.tab;
    const trailing =
      item.tab === "transcribe" && runningPercent !== null ? (
        <span className="nav-metric">{runningPercent}%</span>
      ) : item.tab === "updates" && updateBadgeLabel ? (
        <span className="nav-badge">
          <span className="nav-badge-dot" aria-hidden="true" />
          <span>{updateBadgeLabel}</span>
        </span>
      ) : null;
    return (
      <li key={item.tab}>
        <button
          type="button"
          className={`nav-item${active ? " is-active" : ""}`}
          aria-current={active ? "page" : undefined}
          aria-label={collapsed ? item.label : undefined}
          title={collapsed ? item.label : undefined}
          onClick={() => onTab(item.tab)}
        >
          <Icon name={item.icon} size={18} />
          {!collapsed && <span className="nav-label">{item.label}</span>}
          {!collapsed && trailing}
        </button>
      </li>
    );
  };

  return (
    <aside className={`sidebar${collapsed ? " is-collapsed" : ""}`}>
      <div>
        <div className="sidebar-head">
          {!collapsed && (
            <div className="brand">
              <svg width="20" height="20" viewBox="0 0 24 24" fill="none" aria-hidden="true">
                <rect x="3" y="8" width="2.5" height="8" rx="1.25" fill="currentColor" />
                <rect x="8" y="4" width="2.5" height="16" rx="1.25" fill="currentColor" />
                <rect x="13" y="6" width="2.5" height="12" rx="1.25" fill="currentColor" />
                <path
                  d="M18.5 7V17"
                  stroke="currentColor"
                  strokeWidth="2.5"
                  strokeLinecap="round"
                />
              </svg>
              <span className="brand-name">AthanScribe</span>
            </div>
          )}
          <button
            type="button"
            className="icon-button sidebar-toggle"
            onClick={onToggleCollapsed}
            aria-label={collapsed ? "Expand sidebar" : "Collapse sidebar"}
            title={collapsed ? "Expand sidebar" : "Collapse sidebar"}
          >
            <Icon name={collapsed ? "dock_to_right" : "dock_to_left"} size={18} />
          </button>
        </div>
        <nav aria-label="Primary navigation" className="sidebar-nav">
          <ul className="nav-list">
            {PRIMARY_ITEMS.map(renderItem)}
            <li className="nav-separator" role="separator" />
            {SECONDARY_ITEMS.map(renderItem)}
          </ul>
        </nav>
      </div>
      <div className="sidebar-status">
        <div
          className={`status-line${status.tone ? ` status-${status.tone}` : ""}`}
          title={collapsed ? status.text : undefined}
        >
          <Icon name={status.icon} size={16} />
          {!collapsed && <span>{status.text}</span>}
        </div>
      </div>
    </aside>
  );
}
