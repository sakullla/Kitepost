import { useEffect, useRef, type KeyboardEvent, type ReactNode } from "react";

import { isImeComposing } from "../hooks/useShortcuts";

export interface Confirmation {
  title: string;
  message: string;
  action: string;
  proceed: () => void;
}

interface ModalProps {
  label: string;
  className?: string;
  children: ReactNode;
  onClose: () => void;
}

const FOCUSABLE_SELECTOR = [
  "a[href]",
  "button:not([disabled])",
  "input:not([disabled]):not([type='hidden'])",
  "select:not([disabled])",
  "textarea:not([disabled])",
  "[tabindex]:not([tabindex='-1'])",
].join(", ");

function getFocusableElements(container: HTMLElement): HTMLElement[] {
  return Array.from(container.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR)).filter(
    (el) => !el.hasAttribute("disabled") && el.getAttribute("aria-hidden") !== "true",
  );
}

export function Modal({ label, className = "", children, onClose }: ModalProps) {
  const ref = useRef<HTMLDialogElement>(null);
  const previousFocusRef = useRef<HTMLElement | null>(null);
  const capturedFocusRef = useRef(false);

  if (!capturedFocusRef.current) {
    capturedFocusRef.current = true;
    if (typeof document !== "undefined" && document.activeElement instanceof HTMLElement) {
      previousFocusRef.current = document.activeElement;
    }
  }

  useEffect(() => {
    const dialog = ref.current;
    if (!dialog) return;

    if (
      (!previousFocusRef.current ||
        !previousFocusRef.current.isConnected ||
        dialog.contains(previousFocusRef.current)) &&
      document.activeElement instanceof HTMLElement &&
      !dialog.contains(document.activeElement) &&
      document.activeElement !== document.body &&
      document.activeElement !== document.documentElement
    ) {
      previousFocusRef.current = document.activeElement;
    }

    if (!dialog.open) {
      dialog.showModal();
    }

    if (!dialog.contains(document.activeElement)) {
      const focusable = getFocusableElements(dialog);
      if (focusable.length > 0) {
        focusable[0].focus();
      } else {
        dialog.focus();
      }
    }

    return () => {
      const activeBeforeClose = document.activeElement;
      const focusWasInsideDialog = Boolean(activeBeforeClose && dialog.contains(activeBeforeClose));
      if (dialog.open) {
        dialog.close();
      }
      const active = document.activeElement;
      const shouldRestore =
        focusWasInsideDialog ||
        !active ||
        active === document.body ||
        active === document.documentElement ||
        dialog.contains(active);
      const prev = previousFocusRef.current;
      if (shouldRestore && prev && prev.isConnected && !dialog.contains(prev)) {
        prev.focus();
      }
    };
  }, []);

  const handleKeyDown = (event: KeyboardEvent<HTMLDialogElement>) => {
    if (isImeComposing(event.nativeEvent)) return;

    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      onClose();
      return;
    }

    if (event.key === "Tab") {
      const dialog = ref.current;
      if (!dialog) return;
      const focusable = getFocusableElements(dialog);
      if (focusable.length === 0) {
        event.preventDefault();
        return;
      }
      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      const active = document.activeElement as HTMLElement | null;

      if (event.shiftKey) {
        if (!active || active === first || !dialog.contains(active)) {
          event.preventDefault();
          last.focus();
        }
      } else if (!active || active === last || !dialog.contains(active)) {
        event.preventDefault();
        first.focus();
      }
    }
  };

  return (
    <dialog
      ref={ref}
      tabIndex={-1}
      className={`modal-card ${className}`.trim()}
      aria-label={label}
      aria-modal="true"
      onKeyDown={handleKeyDown}
      onCancel={(event) => {
        event.preventDefault();
        onClose();
      }}
    >
      {children}
    </dialog>
  );
}

export function ConfirmDialog({ value, onClose }: { value: Confirmation; onClose: () => void }) {
  return (
    <Modal className="confirmation" label={value.title} onClose={onClose}>
      <h2>{value.title}</h2>
      <p>{value.message}</p>
      <div className="button-row">
        <button type="button" className="secondary-button" onClick={onClose}>
          取消
        </button>
        <button
          type="button"
          className="danger-button"
          onClick={() => {
            onClose();
            value.proceed();
          }}
        >
          {value.action}
        </button>
      </div>
    </Modal>
  );
}
