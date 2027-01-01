import {
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactNode,
} from "react";

import { isImeComposing } from "../../hooks/useShortcuts";
import { Check, ChevronDown, Search } from "./Icons";

export interface SelectOption<T extends string = string> {
  value: T;
  label: string;
  description?: string;
  badge?: ReactNode;
  dotColor?: string;
  disabled?: boolean;
  className?: string;
}

export interface SelectMenuProps<T extends string = string> {
  value: T;
  options: ReadonlyArray<SelectOption<T>>;
  onChange: (value: T) => void;
  ariaLabel: string;
  placeholder?: string;
  disabled?: boolean;
  searchable?: boolean;
  searchPlaceholder?: string;
  className?: string;
  triggerClassName?: string;
  menuClassName?: string;
  align?: "left" | "right";
  leading?: ReactNode;
  size?: "sm" | "md";
  dataTestId?: string;
}

export function SelectMenu<T extends string = string>({
  value,
  options,
  onChange,
  ariaLabel,
  placeholder = "请选择…",
  disabled = false,
  searchable = false,
  searchPlaceholder = "筛选…",
  className = "",
  triggerClassName = "",
  menuClassName = "",
  align = "left",
  leading,
  size = "md",
  dataTestId,
}: SelectMenuProps<T>) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [highlightedIndex, setHighlightedIndex] = useState(0);

  const rootRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const optionRefs = useRef<Map<string, HTMLButtonElement>>(new Map());
  const listboxId = useId();

  const selectedOption = useMemo(
    () => options.find((opt) => opt.value === value) ?? null,
    [options, value],
  );

  const filteredOptions = useMemo(() => {
    const trimmed = query.trim().toLowerCase();
    if (!searchable || !trimmed) return options;
    return options.filter(
      (opt) =>
        opt.label.toLowerCase().includes(trimmed) ||
        opt.value.toLowerCase().includes(trimmed) ||
        (opt.description ?? "").toLowerCase().includes(trimmed),
    );
  }, [options, query, searchable]);

  const closeMenu = (restoreFocus = false) => {
    setOpen(false);
    setQuery("");
    if (restoreFocus) {
      triggerRef.current?.focus();
    }
  };

  const openMenu = () => {
    if (disabled) return;
    setOpen(true);
    const currentIdx = options.findIndex((opt) => opt.value === value && !opt.disabled);
    const firstEnabled = options.findIndex((opt) => !opt.disabled);
    setHighlightedIndex(currentIdx >= 0 ? currentIdx : Math.max(0, firstEnabled));
  };

  useEffect(() => {
    if (!open) return;
    const handlePointerDown = (event: MouseEvent) => {
      if (rootRef.current && !rootRef.current.contains(event.target as Node)) {
        closeMenu(false);
      }
    };
    const handleKeyDown = (event: globalThis.KeyboardEvent) => {
      if (isImeComposing(event)) return;
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        closeMenu(true);
      }
    };
    window.addEventListener("mousedown", handlePointerDown);
    window.addEventListener("keydown", handleKeyDown);
    return () => {
      window.removeEventListener("mousedown", handlePointerDown);
      window.removeEventListener("keydown", handleKeyDown);
    };
  }, [open]);

  useEffect(() => {
    if (!open) return;
    if (searchable) {
      searchRef.current?.focus();
    } else {
      const active = filteredOptions[highlightedIndex];
      if (active) {
        optionRefs.current.get(active.value)?.scrollIntoView?.({ block: "nearest" });
      }
    }
  }, [open, searchable]);

  useEffect(() => {
    if (!open) return;
    if (highlightedIndex >= filteredOptions.length) {
      setHighlightedIndex(0);
    }
  }, [filteredOptions.length, highlightedIndex, open]);

  const selectOption = (opt: SelectOption<T>) => {
    if (opt.disabled) return;
    onChange(opt.value);
    closeMenu(true);
  };

  const moveHighlight = (delta: 1 | -1) => {
    if (filteredOptions.length === 0) return;
    let next = highlightedIndex;
    for (let step = 0; step < filteredOptions.length; step += 1) {
      next = (next + delta + filteredOptions.length) % filteredOptions.length;
      if (!filteredOptions[next].disabled) {
        setHighlightedIndex(next);
        optionRefs.current.get(filteredOptions[next].value)?.scrollIntoView?.({ block: "nearest" });
        return;
      }
    }
  };

  const jumpHighlight = (edge: "start" | "end") => {
    if (filteredOptions.length === 0) return;
    const indices =
      edge === "start"
        ? filteredOptions.map((_, i) => i)
        : filteredOptions.map((_, i) => filteredOptions.length - 1 - i);
    for (const idx of indices) {
      if (!filteredOptions[idx].disabled) {
        setHighlightedIndex(idx);
        optionRefs.current.get(filteredOptions[idx].value)?.scrollIntoView?.({ block: "nearest" });
        return;
      }
    }
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLElement>) => {
    if (isImeComposing(event.nativeEvent)) return;

    if (!open) {
      if (
        event.key === "ArrowDown" ||
        event.key === "ArrowUp" ||
        event.key === "Enter" ||
        event.key === " "
      ) {
        event.preventDefault();
        openMenu();
      }
      return;
    }

    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      closeMenu(true);
    } else if (event.key === "Tab") {
      closeMenu(false);
    } else if (event.key === "ArrowDown") {
      event.preventDefault();
      moveHighlight(1);
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      moveHighlight(-1);
    } else if (event.key === "Home") {
      event.preventDefault();
      jumpHighlight("start");
    } else if (event.key === "End") {
      event.preventDefault();
      jumpHighlight("end");
    } else if (event.key === "Enter" || (!searchable && event.key === " ")) {
      event.preventDefault();
      const target = filteredOptions[highlightedIndex];
      if (target && !target.disabled) {
        selectOption(target);
      }
    }
  };

  const activeDescendant =
    open && filteredOptions[highlightedIndex]
      ? `${listboxId}-opt-${highlightedIndex}`
      : undefined;

  return (
    <div
      ref={rootRef}
      className={`select-menu select-menu-${size}${open ? " open" : ""}${className ? ` ${className}` : ""}`}
      data-testid={dataTestId}
    >
      <button
        ref={triggerRef}
        type="button"
        role="combobox"
        aria-label={ariaLabel}
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={open ? listboxId : undefined}
        aria-activedescendant={activeDescendant}
        data-value={value}
        disabled={disabled}
        className={`select-menu-trigger${triggerClassName ? ` ${triggerClassName}` : ""}`}
        onClick={() => (open ? closeMenu(false) : openMenu())}
        onKeyDown={handleKeyDown}
      >
        {leading && <span className="select-menu-leading">{leading}</span>}
        {selectedOption?.dotColor && (
          <span
            className="select-menu-dot"
            style={{ backgroundColor: selectedOption.dotColor }}
            aria-hidden="true"
          />
        )}
        {selectedOption?.badge && <span className="select-menu-badge">{selectedOption.badge}</span>}
        <span
          className={`select-menu-value${!selectedOption ? " placeholder" : ""}${selectedOption?.className ? ` ${selectedOption.className}` : ""}`}
        >
          {selectedOption ? selectedOption.label : placeholder}
        </span>
        <ChevronDown size={13} strokeWidth={1.85} className="select-menu-chevron" aria-hidden="true" />
      </button>

      {open && (
        <div
          className={`select-menu-popover align-${align}${menuClassName ? ` ${menuClassName}` : ""}`}
          onKeyDown={handleKeyDown}
        >
          {searchable && (
            <div className="select-menu-search">
              <Search size={13} strokeWidth={1.75} aria-hidden="true" />
              <input
                ref={searchRef}
                type="search"
                aria-label={`${ariaLabel} 筛选`}
                placeholder={searchPlaceholder}
                value={query}
                onChange={(event) => {
                  setQuery(event.target.value);
                  setHighlightedIndex(0);
                }}
              />
            </div>
          )}
          <div
            id={listboxId}
            role="listbox"
            aria-label={ariaLabel}
            className="select-menu-list"
          >
            {filteredOptions.length === 0 ? (
              <div className="select-menu-empty">无匹配项</div>
            ) : (
              filteredOptions.map((opt, idx) => {
                const isSelected = opt.value === value;
                const isHighlighted = idx === highlightedIndex;
                return (
                  <button
                    key={opt.value || "__empty__"}
                    id={`${listboxId}-opt-${idx}`}
                    ref={(el) => {
                      if (el) optionRefs.current.set(opt.value, el);
                      else optionRefs.current.delete(opt.value);
                    }}
                    type="button"
                    role="option"
                    aria-selected={isSelected}
                    disabled={opt.disabled}
                    className={`select-menu-option${isSelected ? " selected" : ""}${isHighlighted ? " highlighted" : ""}${opt.className ? ` ${opt.className}` : ""}`}
                    onMouseEnter={() => setHighlightedIndex(idx)}
                    onClick={() => selectOption(opt)}
                  >
                    <span className="select-menu-option-main">
                      {opt.dotColor && (
                        <span
                          className="select-menu-dot"
                          style={{ backgroundColor: opt.dotColor }}
                          aria-hidden="true"
                        />
                      )}
                      {opt.badge && <span className="select-menu-badge">{opt.badge}</span>}
                      <span className="select-menu-option-text">
                        <span className="select-menu-option-label">{opt.label}</span>
                        {opt.description && (
                          <span className="select-menu-option-desc">{opt.description}</span>
                        )}
                      </span>
                    </span>
                    {isSelected && (
                      <Check size={13} strokeWidth={2.2} className="select-menu-check" aria-hidden="true" />
                    )}
                  </button>
                );
              })
            )}
          </div>
        </div>
      )}
    </div>
  );
}
