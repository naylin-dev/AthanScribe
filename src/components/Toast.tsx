import Icon from "./Icon";

interface ToastData {
  kind: "success" | "error" | "info";
  message: string;
  title?: string;
}

interface Props {
  toast: ToastData | null;
  onDismiss: () => void;
}

const DEFAULT_TITLE: Record<ToastData["kind"], string> = {
  success: "Saved",
  error: "Something went wrong",
  info: "Notice",
};

const TOAST_ICON: Record<ToastData["kind"], string> = {
  success: "check_circle",
  error: "error",
  info: "info",
};

export default function Toast({ toast, onDismiss }: Props) {
  if (!toast) return null;
  return (
    <div className={`toast toast-${toast.kind}`} role={toast.kind === "error" ? "alert" : "status"}>
      <span className="toast-icon">
        <Icon name={TOAST_ICON[toast.kind]} size={18} />
      </span>
      <div className="toast-body">
        <strong>{toast.title ?? DEFAULT_TITLE[toast.kind]}</strong>
        <span className="toast-detail">{toast.message}</span>
      </div>
      <button type="button" className="icon-button toast-close" onClick={onDismiss} aria-label="Dismiss">
        <Icon name="close" size={16} />
      </button>
    </div>
  );
}

export type { ToastData };
