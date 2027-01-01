import {
  forwardRef,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ClipboardEvent,
  type FocusEvent,
  type KeyboardEvent,
} from "react";

import {
  extractVariableNames,
  filterScopeVariables,
  findCompletionTrigger,
  getSafePreviewValue,
  sourceKindShortLabel,
  type CompletionTrigger,
  type ResolvedVariable,
} from "../variables";

export interface VariableChipsProps {
  value: string;
  variableScope?: Map<string, ResolvedVariable>;
  onAddMissingVariable?: (name: string, target: "environment" | "collection") => void;
  canAddToEnvironment?: boolean;
  canAddToCollection?: boolean;
  fieldSecret?: boolean;
}

export function VariableChips({
  value,
  variableScope,
  onAddMissingVariable,
  canAddToEnvironment = true,
  canAddToCollection = false,
  fieldSecret = false,
}: VariableChipsProps) {
  const [hoveredVar, setHoveredVar] = useState<string | null>(null);

  const referencedVars = useMemo(() => {
    if (!variableScope) return [];
    return extractVariableNames(value);
  }, [value, variableScope]);

  useEffect(() => {
    if (hoveredVar && !referencedVars.includes(hoveredVar)) {
      setHoveredVar(null);
    }
  }, [hoveredVar, referencedVars]);

  if (!variableScope || referencedVars.length === 0) {
    return null;
  }

  return (
    <div className="var-chips-row" data-testid="variable-chips">
      {referencedVars.map((varName) => {
        const resolved = variableScope.get(varName);
        const isMissing = !resolved;
        const preview = resolved ? getSafePreviewValue(resolved, fieldSecret) : null;
        const isSecret = Boolean(preview?.redacted);
        const chipState = isMissing ? "missing" : isSecret ? "secret" : "resolved";
        const open = hoveredVar === varName;

        return (
          <span
            key={varName}
            className="var-chip-anchor"
            onMouseEnter={() => setHoveredVar(varName)}
            onMouseLeave={() => setHoveredVar((current) => (current === varName ? null : current))}
            onBlur={(event) => {
              if (!event.currentTarget.contains(event.relatedTarget as Node | null)) {
                setHoveredVar((current) => (current === varName ? null : current));
              }
            }}
          >
            <button
              type="button"
              className={`var-chip ${chipState}`}
              data-testid={`var-chip-${varName}`}
              data-var-status={isMissing ? "missing" : "resolved"}
              data-var-secret={isSecret ? "true" : "false"}
              aria-label={
                isMissing
                  ? `变量 ${varName}（未定义）`
                  : isSecret
                    ? `变量 ${varName}（已解析，敏感）`
                    : `变量 ${varName}（已解析）`
              }
              onFocus={() => setHoveredVar(varName)}
              onClick={() => setHoveredVar((current) => (current === varName ? null : varName))}
            >
              {isMissing ? "⚠ " : isSecret ? "🔒 " : ""}
              {`{{${varName}}}`}
            </button>

            {open && (
              <div
                className="var-popover"
                role="tooltip"
                data-testid="variable-preview-popover"
              >
                <div className="var-popover-head">
                  <code>{`{{${varName}}}`}</code>
                  {isMissing ? (
                    <span className="var-popover-badge missing">未定义</span>
                  ) : (
                    <span className="var-popover-badge source">{resolved.sourceLabel}</span>
                  )}
                </div>
                {isMissing ? (
                  <div className="var-popover-body">
                    <p className="var-popover-note">当前作用域未定义此变量。</p>
                    {onAddMissingVariable && (
                      <div className="var-popover-actions">
                        {canAddToEnvironment && (
                          <button
                            type="button"
                            className="primary-button small"
                            onClick={() => {
                              setHoveredVar(null);
                              onAddMissingVariable(varName, "environment");
                            }}
                          >
                            去环境添加
                          </button>
                        )}
                        {canAddToCollection && (
                          <button
                            type="button"
                            className="secondary-button small"
                            onClick={() => {
                              setHoveredVar(null);
                              onAddMissingVariable(varName, "collection");
                            }}
                          >
                            去集合添加
                          </button>
                        )}
                      </div>
                    )}
                  </div>
                ) : (
                  <div className="var-popover-body">
                    {preview?.redacted && (
                      <span className="var-secret-pill">敏感值已脱敏</span>
                    )}
                    <code
                      className="var-popover-value"
                      data-testid="variable-preview-value"
                    >
                      {preview?.text}
                    </code>
                  </div>
                )}
              </div>
            )}
          </span>
        );
      })}
    </div>
  );
}

export interface VariableInputProps {
  value: string;
  onChange: (value: string) => void;
  variableScope?: Map<string, ResolvedVariable>;
  onAddMissingVariable?: (name: string, target: "environment" | "collection") => void;
  canAddToEnvironment?: boolean;
  canAddToCollection?: boolean;
  fieldSecret?: boolean;
  "aria-label"?: string;
  className?: string;
  wrapperClassName?: string;
  placeholder?: string;
  type?: string;
  readOnly?: boolean;
  disabled?: boolean;
  autoFocus?: boolean;
  autoComplete?: string;
  spellCheck?: boolean;
  list?: string;
  id?: string;
  name?: string;
  onKeyDown?: (event: KeyboardEvent<HTMLInputElement>) => void;
  onPaste?: (event: ClipboardEvent<HTMLInputElement>) => void;
  onFocus?: (event: FocusEvent<HTMLInputElement>) => void;
  onBlur?: (event: FocusEvent<HTMLInputElement>) => void;
}

export const VariableInput = forwardRef<HTMLInputElement, VariableInputProps>(
  function VariableInput(
    {
      value,
      onChange,
      variableScope,
      onAddMissingVariable,
      canAddToEnvironment = true,
      canAddToCollection = false,
      fieldSecret = false,
      "aria-label": ariaLabel,
      className,
      wrapperClassName,
      placeholder,
      type = "text",
      readOnly = false,
      disabled = false,
      autoFocus,
      autoComplete = "off",
      spellCheck = false,
      list,
      id,
      name,
      onKeyDown,
      onPaste,
      onFocus,
      onBlur,
    },
    forwardedRef,
  ) {
    const innerRef = useRef<HTMLInputElement | null>(null);
    const setRefs = (el: HTMLInputElement | null) => {
      innerRef.current = el;
      if (typeof forwardedRef === "function") {
        forwardedRef(el);
      } else if (forwardedRef) {
        forwardedRef.current = el;
      }
    };

    const [trigger, setTrigger] = useState<CompletionTrigger | null>(null);
    const [activeIndex, setActiveIndex] = useState(0);

    const suggestions = useMemo(() => {
      if (!trigger || !variableScope || variableScope.size === 0) return [];
      return filterScopeVariables(variableScope, trigger.query).slice(0, 12);
    }, [trigger, variableScope]);

    useEffect(() => {
      setActiveIndex(0);
    }, [trigger?.query, suggestions.length]);

    const referencedVars = useMemo(() => {
      if (!variableScope) return [];
      return extractVariableNames(value);
    }, [value, variableScope]);

    const updateTriggerFromInput = (nextValue: string, cursorPos: number | null) => {
      if (readOnly || disabled || !variableScope || variableScope.size === 0) {
        setTrigger(null);
        return;
      }
      const pos = cursorPos ?? nextValue.length;
      setTrigger(findCompletionTrigger(nextValue, pos));
    };

    const applyCompletion = (variable: ResolvedVariable) => {
      if (!trigger) return;
      const inserted = `{{${variable.key}}}`;
      const nextValue = value.slice(0, trigger.start) + inserted + value.slice(trigger.end);
      const nextCursor = trigger.start + inserted.length;
      setTrigger(null);
      onChange(nextValue);
      requestAnimationFrame(() => {
        const input = innerRef.current;
        if (input) {
          input.focus();
          try {
            input.setSelectionRange(nextCursor, nextCursor);
          } catch {
            // Some input types do not support selection ranges.
          }
        }
      });
    };

    const handleKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
      if (trigger && suggestions.length > 0) {
        if (event.key === "ArrowDown") {
          event.preventDefault();
          setActiveIndex((idx) => (idx + 1) % suggestions.length);
          return;
        }
        if (event.key === "ArrowUp") {
          event.preventDefault();
          setActiveIndex((idx) => (idx - 1 + suggestions.length) % suggestions.length);
          return;
        }
        if ((event.key === "Enter" || event.key === "Tab") && !event.nativeEvent.isComposing) {
          event.preventDefault();
          const chosen = suggestions[activeIndex] ?? suggestions[0];
          if (chosen) applyCompletion(chosen);
          return;
        }
        if (event.key === "Escape") {
          event.preventDefault();
          event.stopPropagation();
          setTrigger(null);
          return;
        }
      }
      onKeyDown?.(event);
    };

    const hasMissing = referencedVars.some((varName) => !variableScope?.has(varName));

    return (
      <div
        className={`var-input-wrapper${wrapperClassName ? ` ${wrapperClassName}` : ""}${
          hasMissing ? " has-missing-var" : ""
        }`}
      >
        <input
          ref={setRefs}
          id={id}
          name={name}
          type={type}
          className={className}
          aria-label={ariaLabel}
          value={value}
          placeholder={placeholder}
          readOnly={readOnly}
          disabled={disabled}
          autoFocus={autoFocus}
          autoComplete={autoComplete}
          spellCheck={spellCheck}
          list={list}
          onChange={(event) => {
            const nextValue = event.target.value;
            onChange(nextValue);
            updateTriggerFromInput(nextValue, event.target.selectionStart);
          }}
          onKeyUp={(event) => {
            if (
              event.key === "ArrowDown" ||
              event.key === "ArrowUp" ||
              event.key === "Escape" ||
              event.key === "Enter" ||
              event.key === "Tab"
            ) {
              return;
            }
            updateTriggerFromInput(event.currentTarget.value, event.currentTarget.selectionStart);
          }}
          onClick={(event) => {
            updateTriggerFromInput(event.currentTarget.value, event.currentTarget.selectionStart);
          }}
          onKeyDown={handleKeyDown}
          onPaste={onPaste}
          onFocus={onFocus}
          onBlur={(event) => {
            // Delay closing so clicks on autocomplete items still register.
            if (!event.currentTarget.parentElement?.contains(event.relatedTarget as Node | null)) {
              setTrigger(null);
            }
            onBlur?.(event);
          }}
        />

        {trigger && suggestions.length > 0 && (
          <div
            className="var-autocomplete"
            role="listbox"
            aria-label="变量补全"
            data-testid="variable-autocomplete"
          >
            {suggestions.map((entry, idx) => {
              const preview = getSafePreviewValue(entry, fieldSecret);
              return (
                <button
                  key={`${entry.sourceKind}:${entry.key}`}
                  type="button"
                  role="option"
                  aria-selected={idx === activeIndex}
                  className={`var-autocomplete-item${idx === activeIndex ? " active" : ""}`}
                  onMouseDown={(event) => {
                    event.preventDefault();
                    applyCompletion(entry);
                  }}
                >
                  <span className="var-ac-main">
                    <code className="var-ac-name">{`{{${entry.key}}}`}</code>
                    <span className={`var-source-pill ${entry.sourceKind}`}>
                      {sourceKindShortLabel(entry.sourceKind)}
                    </span>
                    {preview.redacted && <span className="var-secret-pill">敏感</span>}
                  </span>
                  <span className="var-ac-preview" title={preview.redacted ? "敏感变量已脱敏" : preview.text}>
                    {preview.text}
                  </span>
                </button>
              );
            })}
          </div>
        )}

        <VariableChips
          value={value}
          variableScope={variableScope}
          onAddMissingVariable={onAddMissingVariable}
          canAddToEnvironment={canAddToEnvironment}
          canAddToCollection={canAddToCollection}
          fieldSecret={fieldSecret}
        />
      </div>
    );
  },
);
