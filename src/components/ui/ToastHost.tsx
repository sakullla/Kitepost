import { AlertCircle, AlertTriangle, CheckCircle2, Info, X } from "./Icons";

export interface ToastItem {
  id: string;
  kind: "info" | "success" | "warning" | "error";
  message: string;
}

interface ToastHostProps {
  toasts: ToastItem[];
  onDismiss: (id: string) => void;
}

function ToastIcon({ kind }: { kind: ToastItem["kind"] }) {
  switch (kind) {
    case "error":
      return <AlertCircle size={15} strokeWidth={2} aria-hidden="true" />;
    case "warning":
      return <AlertTriangle size={15} strokeWidth={2} aria-hidden="true" />;
    case "success":
      return <CheckCircle2 size={15} strokeWidth={2} aria-hidden="true" />;
    default:
      return <Info size={15} strokeWidth={2} aria-hidden="true" />;
  }
}

export function ToastHost({ toasts, onDismiss }: ToastHostProps) {
  if (toasts.length === 0) return null;

  return (
    <div className="toast-host" aria-live="polite" data-testid="toast-host">
      {toasts.map((toast, idx) => {
        const isPrimary = idx === toasts.length - 1;
        return (
          <div
            key={toast.id}
            className={`toast-card toast-${toast.kind}`}
            role={toast.kind === "error" ? "alert" : "status"}
            data-testid={isPrimary ? "app-notice" : undefined}
          >
            <span className="toast-icon">
              <ToastIcon kind={toast.kind} />
            </span>
            <span className="toast-message">{toast.message}</span>
            <button
              type="button"
              className="toast-close"
              aria-label="关闭提示"
              onClick={() => onDismiss(toast.id)}
            >
              <X size={13} strokeWidth={2} aria-hidden="true" />
            </button>
          </div>
        );
      })}
    </div>
  );
}
