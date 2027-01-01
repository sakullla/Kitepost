import { useEffect, useRef, type ReactNode } from "react";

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

export function Modal({ label, className = "", children, onClose }: ModalProps) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const dialog = ref.current!;
    dialog.showModal();
    return () => dialog.close();
  }, []);

  return (
    <dialog ref={ref} className={`modal-card ${className}`} aria-label={label} onCancel={onClose}>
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
