import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactNode,
  type RefObject,
} from "react";

import { isImeComposing } from "../../hooks/useShortcuts";
import { Check } from "./Icons";

export type PopoverMenuEntry =
  | {
      type: "divider";
      id: string;
    }
  | {
      type?: "item";
      id: string;
      label: string;
      ariaLabel?: string;
      icon?: ReactNode;
      shortcut?: string;
      danger?: boolean;
      disabled?: boolean;
      checked?: boolean;
      swatches?: [string, string, string];
      onSelect: () => void;
    };

interface MenuSurfaceProps {
  ariaLabel: string;
  entries: PopoverMenuEntry[];
  onClose: (restoreFocus: boolean) => void;
  className?: string;
  style?: React.CSSProperties;
  autoFocusFirst?: boolean;
  ignoreOutsideRef?: RefObject<HTMLElement | null>;
}

export function PopoverMenuSurface({
  ariaLabel,
  entries,
  onClose,
  className = "",
  style,
  autoFocusFirst = true,
  ignoreOutsideRef,
}: MenuSurfaceProps) {
  const menuRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const handlePointerDown = (event: MouseEvent) => {
      const target = event.target as Node | null;
      if (!target) return;
      if (menuRef.current?.contains(target)) return;
      if (ignoreOutsideRef?.current?.contains(target)) return;
      onClose(false);
    };
    const handleKeyDown = (event: globalThis.KeyboardEvent) => {
      if (isImeComposing(event)) return;
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        onClose(true);
      }
    };
    window.addEventListener("mousedown", handlePointerDown);
    window.addEventListener("keydown", handleKeyDown);
    return () => {
      window.removeEventListener("mousedown", handlePointerDown);
      window.removeEventListener("keydown", handleKeyDown);
    };
  }, [ignoreOutsideRef, onClose]);

  useEffect(() => {
    if (!autoFocusFirst || !menuRef.current) return;
    const first = menuRef.current.querySelector<HTMLButtonElement>("button:not([disabled])");
    first?.focus();
  }, [autoFocusFirst]);

  const handleKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (isImeComposing(event.nativeEvent)) return;
    if (event.key === "Tab") {
      onClose(true);
      return;
    }
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      onClose(true);
      return;
    }
    const items = Array.from(
      menuRef.current?.querySelectorAll<HTMLButtonElement>("button:not([disabled])") ?? [],
    );
    if (items.length === 0) return;
    const currentIndex = items.indexOf(document.activeElement as HTMLButtonElement);
    if (event.key === "ArrowDown") {
      event.preventDefault();
      items[(currentIndex + 1 + items.length) % items.length]?.focus();
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      items[(currentIndex - 1 + items.length) % items.length]?.focus();
    } else if (event.key === "Home") {
      event.preventDefault();
      items[0]?.focus();
    } else if (event.key === "End") {
      event.preventDefault();
      items[items.length - 1]?.focus();
    }
  };

  return (
    <div
      ref={menuRef}
      role="menu"
      aria-label={ariaLabel}
      className={`popover-menu${className ? ` ${className}` : ""}`}
      style={style}
      onKeyDown={handleKeyDown}
    >
      {entries.map((entry) => {
        if (entry.type === "divider") {
          return <div key={entry.id} className="menu-divider" role="separator" />;
        }
        return (
          <button
            key={entry.id}
            type="button"
            role="menuitem"
            aria-label={entry.ariaLabel}
            disabled={entry.disabled}
            className={`popover-menu-item${entry.danger ? " danger" : ""}${entry.checked ? " checked" : ""}`}
            onClick={(event) => {
              event.stopPropagation();
              onClose(false);
              entry.onSelect();
            }}
          >
            <span className="popover-menu-item-left">
              {entry.swatches ? (
                <span className="theme-swatch-group" aria-hidden="true">
                  {entry.swatches.map((color, idx) => (
                    <span
                      key={idx}
                      className="theme-swatch-dot"
                      style={{ backgroundColor: color }}
                    />
                  ))}
                </span>
              ) : (
                entry.icon && <span className="popover-menu-icon">{entry.icon}</span>
              )}
              <span className="popover-menu-label">{entry.label}</span>
            </span>
            <span className="popover-menu-item-right">
              {entry.shortcut && <kbd className="shortcut-kbd">{entry.shortcut}</kbd>}
              {entry.checked && <Check size={13} strokeWidth={2.2} aria-hidden="true" />}
            </span>
          </button>
        );
      })}
    </div>
  );
}

export interface PopoverMenuTriggerProps {
  ariaLabel: string;
  menuLabel: string;
  title?: string;
  triggerClassName?: string;
  menuClassName?: string;
  align?: "left" | "right";
  placement?: "bottom" | "top";
  dataTestId?: string;
  triggerContent: ReactNode;
  entries: PopoverMenuEntry[];
}

export function PopoverMenu({
  ariaLabel,
  menuLabel,
  title,
  triggerClassName = "",
  menuClassName = "",
  align = "right",
  placement = "bottom",
  dataTestId,
  triggerContent,
  entries,
}: PopoverMenuTriggerProps) {
  const [open, setOpen] = useState(false);
  const triggerRef = useRef<HTMLButtonElement>(null);

  const handleClose = useCallback((restoreFocus: boolean) => {
    setOpen(false);
    if (restoreFocus) {
      triggerRef.current?.focus();
    }
  }, []);

  return (
    <span className="popover-menu-anchor">
      <button
        ref={triggerRef}
        type="button"
        className={triggerClassName}
        aria-label={ariaLabel}
        aria-haspopup="menu"
        aria-expanded={open}
        title={title}
        data-testid={dataTestId}
        onClick={(event) => {
          event.stopPropagation();
          setOpen((current) => !current);
        }}
      >
        {triggerContent}
      </button>
      {open && (
        <PopoverMenuSurface
          ariaLabel={menuLabel}
          entries={entries}
          onClose={handleClose}
          ignoreOutsideRef={triggerRef}
          className={`popover-menu-anchored align-${align} place-${placement}${menuClassName ? ` ${menuClassName}` : ""}`}
        />
      )}
    </span>
  );
}
