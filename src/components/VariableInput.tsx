import {
  forwardRef,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ClipboardEvent,
  type FocusEvent,
  type KeyboardEvent,
  type MouseEvent,
} from "react";
import { AlertTriangle, Lock, Sparkles } from "lucide-react";

import {
  classifyVariableToken,
  filterDynamicVariables,
  filterScopeVariables,
  findCompletionTrigger,
  getSafePreviewValue,
  parseTemplateTokens,
  sourceKindShortLabel,
  type ClassifiedVariableToken,
  type CompletionTrigger,
  type DynamicVariableInfo,
  type ResolvedVariable,
  type TemplateToken,
} from "../variables";

let dismissActiveVariablePopover: (() => void) | null = null;

export function claimActiveVariablePopover(dismiss: () => void) {
  if (dismissActiveVariablePopover && dismissActiveVariablePopover !== dismiss) {
    dismissActiveVariablePopover();
  }
  dismissActiveVariablePopover = dismiss;
}

export function releaseActiveVariablePopover(dismiss: () => void) {
  if (dismissActiveVariablePopover === dismiss) {
    dismissActiveVariablePopover = null;
  }
}

export interface PopoverAnchorRect {
  top: number;
  bottom: number;
  left: number;
  right: number;
}

export function computeFixedPopoverStyle(
  anchorRect: PopoverAnchorRect | null,
  fallbackWrapperRect?: DOMRect | null,
): React.CSSProperties {
  const viewportWidth = typeof window !== "undefined" ? window.innerWidth : 1280;
  const viewportHeight = typeof window !== "undefined" ? window.innerHeight : 800;
  const margin = 8;
  const gap = 6;
  const estimatedWidth = 320;
  const estimatedHeight = 148;

  const hasAnchor =
    anchorRect !== null &&
    (anchorRect.top !== 0 ||
      anchorRect.bottom !== 0 ||
      anchorRect.left !== 0 ||
      anchorRect.right !== 0);

  const hasWrapper =
    fallbackWrapperRect !== null &&
    fallbackWrapperRect !== undefined &&
    (fallbackWrapperRect.width > 0 || fallbackWrapperRect.height > 0);

  const base: PopoverAnchorRect = hasAnchor
    ? anchorRect
    : hasWrapper
      ? {
          top: fallbackWrapperRect.top + 8,
          bottom: fallbackWrapperRect.top + 28,
          left: fallbackWrapperRect.left + 8,
          right: fallbackWrapperRect.left + 80,
        }
      : { top: 8, bottom: 28, left: 8, right: 80 };

  const maxLeft = Math.max(margin, viewportWidth - estimatedWidth - margin);
  const left = Math.max(margin, Math.min(base.left, maxLeft));

  const spaceBelow = viewportHeight - base.bottom - margin;
  const spaceAbove = base.top - margin;

  if (spaceBelow >= estimatedHeight || spaceBelow >= spaceAbove) {
    const top = Math.max(margin, Math.min(base.bottom + gap, viewportHeight - margin - 40));
    return {
      position: "fixed",
      top: `${Math.round(top)}px`,
      bottom: "auto",
      left: `${Math.round(left)}px`,
    };
  }

  const bottom = Math.max(margin, viewportHeight - base.top + gap);
  return {
    position: "fixed",
    top: "auto",
    bottom: `${Math.round(bottom)}px`,
    left: `${Math.round(left)}px`,
  };
}

export interface VariablePreviewPopoverProps {
  classified: ClassifiedVariableToken;
  fieldSecret?: boolean;
  onAddMissingVariable?: (name: string, target: "environment" | "collection") => void;
  canAddToEnvironment?: boolean;
  canAddToCollection?: boolean;
  onClose?: () => void;
  onMouseEnter?: () => void;
  onMouseLeave?: () => void;
  style?: React.CSSProperties;
}

export function VariablePreviewPopover({
  classified,
  fieldSecret = false,
  onAddMissingVariable,
  canAddToEnvironment = true,
  canAddToCollection = false,
  onClose,
  onMouseEnter,
  onMouseLeave,
  style,
}: VariablePreviewPopoverProps) {
  const { name, status, resolved, dynamic } = classified;
  const preview = resolved ? getSafePreviewValue(resolved, fieldSecret) : null;
  const isUnknownDynamic = status === "missing" && name.startsWith("$");

  return (
    <div
      className="var-popover"
      role="tooltip"
      data-testid="variable-preview-popover"
      data-var-name={name}
      data-var-status={status}
      style={style}
      onMouseEnter={onMouseEnter}
      onMouseLeave={onMouseLeave}
    >
      <div className="var-popover-head">
        <code>{`{{${name}}}`}</code>
        {status === "missing" && (
          <span className="var-popover-badge missing">
            <AlertTriangle size={11} strokeWidth={2} aria-hidden="true" />
            未定义
          </span>
        )}
        {status === "dynamic" && (
          <span className="var-popover-badge dynamic">
            <Sparkles size={11} strokeWidth={2} aria-hidden="true" />
            内置动态变量
          </span>
        )}
        {(status === "resolved" || status === "secret") && resolved && (
          <span className="var-popover-badge source">{resolved.sourceLabel}</span>
        )}
      </div>

      {status === "missing" && (
        <div className="var-popover-body">
          <p className="var-popover-note">
            {isUnknownDynamic
              ? "未知内置动态变量，发送时将被阻止。"
              : "当前作用域未定义此变量。"}
          </p>
          {onAddMissingVariable && (canAddToEnvironment || canAddToCollection) && (
            <div className="var-popover-actions">
              {canAddToEnvironment && (
                <button
                  type="button"
                  className="primary-button small"
                  onMouseDown={(event) => event.preventDefault()}
                  onClick={() => {
                    onClose?.();
                    onAddMissingVariable(name, "environment");
                  }}
                >
                  去环境添加
                </button>
              )}
              {canAddToCollection && (
                <button
                  type="button"
                  className="secondary-button small"
                  onMouseDown={(event) => event.preventDefault()}
                  onClick={() => {
                    onClose?.();
                    onAddMissingVariable(name, "collection");
                  }}
                >
                  去集合添加
                </button>
              )}
            </div>
          )}
        </div>
      )}

      {status === "dynamic" && dynamic && (
        <div className="var-popover-body">
          <p className="var-popover-note">{dynamic.description}</p>
          {fieldSecret && (
            <span className="var-secret-pill">
              <Lock size={10} strokeWidth={2} aria-hidden="true" />
              敏感字段发送后自动脱敏
            </span>
          )}
          <div className="var-popover-example-row">
            <span className="var-popover-example-label">示例</span>
            <code className="var-popover-value" data-testid="variable-preview-value">
              {dynamic.example}
            </code>
          </div>
        </div>
      )}

      {(status === "resolved" || status === "secret") && preview && (
        <div className="var-popover-body">
          {preview.redacted && (
            <span className="var-secret-pill">
              <Lock size={10} strokeWidth={2} aria-hidden="true" />
              敏感值已脱敏
            </span>
          )}
          <code className="var-popover-value" data-testid="variable-preview-value">
            {preview.text}
          </code>
        </div>
      )}
    </div>
  );
}

type AutocompleteItem =
  | { kind: "scope"; key: string; entry: ResolvedVariable }
  | { kind: "dynamic"; key: string; entry: DynamicVariableInfo };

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
    const wrapperRef = useRef<HTMLDivElement | null>(null);
    const innerRef = useRef<HTMLInputElement | null>(null);
    const backdropRef = useRef<HTMLDivElement | null>(null);
    const backdropContentRef = useRef<HTMLDivElement | null>(null);
    const closeTimerRef = useRef<number | null>(null);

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
    const [isComposing, setIsComposing] = useState(false);
    const [previewToken, setPreviewToken] = useState<{
      name: string;
      start: number;
      popoverStyle: React.CSSProperties;
    } | null>(null);

    const tokens = useMemo<TemplateToken[]>(() => {
      if (!variableScope || type === "password" || !value) return [];
      return parseTemplateTokens(value);
    }, [type, value, variableScope]);

    const variableTokens = useMemo(
      () => tokens.filter((t): t is TemplateToken & { name: string } => t.type === "variable" && Boolean(t.name)),
      [tokens],
    );

    const showBackdrop = Boolean(
      variableScope && type !== "password" && variableTokens.length > 0 && !isComposing,
    );

    const hasMissing = useMemo(
      () =>
        variableTokens.some(
          (t) => classifyVariableToken(t.name, variableScope, fieldSecret).status === "missing",
        ),
      [fieldSecret, variableScope, variableTokens],
    );

    const { scopeSuggestions, dynamicSuggestions, flatSuggestions } = useMemo(() => {
      if (!trigger || !variableScope) {
        return {
          scopeSuggestions: [] as ResolvedVariable[],
          dynamicSuggestions: [] as DynamicVariableInfo[],
          flatSuggestions: [] as AutocompleteItem[],
        };
      }
      const scopeList = filterScopeVariables(variableScope, trigger.query).slice(0, 10);
      const scopeKeys = new Set(scopeList.map((item) => item.key));
      const dynamicList = filterDynamicVariables(trigger.query).filter(
        (item) => !scopeKeys.has(item.key),
      );
      const flat: AutocompleteItem[] = [
        ...scopeList.map((entry) => ({ kind: "scope" as const, key: entry.key, entry })),
        ...dynamicList.map((entry) => ({ kind: "dynamic" as const, key: entry.key, entry })),
      ];
      return {
        scopeSuggestions: scopeList,
        dynamicSuggestions: dynamicList,
        flatSuggestions: flat,
      };
    }, [trigger, variableScope]);

    useEffect(() => {
      setActiveIndex(0);
    }, [trigger?.query, flatSuggestions.length]);

    useEffect(() => {
      if (!previewToken) return;
      const stillExists = variableTokens.some(
        (token) => token.name === previewToken.name && token.start === previewToken.start,
      );
      if (!stillExists) {
        setPreviewToken(null);
      }
    }, [previewToken, variableTokens]);

    useEffect(() => {
      return () => {
        if (closeTimerRef.current !== null) {
          window.clearTimeout(closeTimerRef.current);
        }
      };
    }, []);

    const clearCloseTimer = () => {
      if (closeTimerRef.current !== null) {
        window.clearTimeout(closeTimerRef.current);
        closeTimerRef.current = null;
      }
    };

    const scheduleClosePreview = () => {
      clearCloseTimer();
      closeTimerRef.current = window.setTimeout(() => {
        setPreviewToken(null);
        closeTimerRef.current = null;
      }, 120);
    };

    const syncBackdropScroll = () => {
      const input = innerRef.current;
      const content = backdropContentRef.current;
      if (!input || !content) return;
      content.style.transform = `translateX(${-input.scrollLeft}px)`;
    };

    useEffect(() => {
      syncBackdropScroll();
    }, [value, showBackdrop]);

    const computeTokenPopoverStyle = (tokenStart: number): React.CSSProperties => {
      const wrapper = wrapperRef.current;
      const mark = backdropRef.current?.querySelector<HTMLElement>(
        `[data-var-start="${tokenStart}"]`,
      );
      const wrapRect = wrapper?.getBoundingClientRect() ?? null;
      const markRect = mark?.getBoundingClientRect() ?? null;
      const hasLayout =
        (markRect !== null && (markRect.width > 0 || markRect.height > 0)) ||
        (wrapRect !== null && (wrapRect.width > 0 || wrapRect.height > 0));
      if (hasLayout) {
        return computeFixedPopoverStyle(
          markRect && (markRect.width > 0 || markRect.height > 0) ? markRect : wrapRect,
          wrapRect,
        );
      }
      return { left: "0px" };
    };

    const closeOwnPopoverRef = useRef<() => void>(() => undefined);
    closeOwnPopoverRef.current = () => {
      clearCloseTimer();
      setPreviewToken(null);
    };
    const stableDismissRef = useRef<() => void>(() => {
      closeOwnPopoverRef.current();
    });

    useEffect(() => {
      const dismiss = stableDismissRef.current;
      return () => releaseActiveVariablePopover(dismiss);
    }, []);

    useEffect(() => {
      if (!previewToken) return;
      const handleScrollOrResize = (event: Event) => {
        const target = event.target as HTMLElement | null;
        if (target?.closest?.('[data-testid="variable-preview-popover"]')) return;
        setPreviewToken(null);
      };
      window.addEventListener("scroll", handleScrollOrResize, true);
      window.addEventListener("resize", handleScrollOrResize);
      return () => {
        window.removeEventListener("scroll", handleScrollOrResize, true);
        window.removeEventListener("resize", handleScrollOrResize);
      };
    }, [previewToken]);

    const openPreviewForToken = (token: { name: string; start: number }) => {
      clearCloseTimer();
      claimActiveVariablePopover(stableDismissRef.current);
      setPreviewToken({
        name: token.name,
        start: token.start,
        popoverStyle: computeTokenPopoverStyle(token.start),
      });
    };

    const updateCursorPreview = (nextValue: string, cursorPos: number | null) => {
      if (!variableScope || type === "password" || cursorPos === null) {
        return;
      }
      const nextTokens = parseTemplateTokens(nextValue);
      const hit = nextTokens.find(
        (token): token is TemplateToken & { name: string } =>
          token.type === "variable" &&
          Boolean(token.name) &&
          cursorPos >= token.start &&
          cursorPos <= token.end,
      );
      if (hit) {
        openPreviewForToken({ name: hit.name, start: hit.start });
      } else {
        setPreviewToken(null);
      }
    };

    const updateTriggerFromInput = (nextValue: string, cursorPos: number | null) => {
      if (readOnly || disabled || !variableScope) {
        setTrigger(null);
        return;
      }
      const pos = cursorPos ?? nextValue.length;
      const nextTrigger = findCompletionTrigger(nextValue, pos);
      setTrigger(nextTrigger);
      if (nextTrigger) {
        setPreviewToken(null);
      }
    };

    const applyCompletion = (key: string) => {
      if (!trigger) return;
      const inserted = `{{${key}}}`;
      const nextValue = value.slice(0, trigger.start) + inserted + value.slice(trigger.end);
      const nextCursor = trigger.start + inserted.length;
      setTrigger(null);
      setPreviewToken(null);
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
          syncBackdropScroll();
        }
      });
    };

    const handleKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
      if (trigger && flatSuggestions.length > 0) {
        if (event.key === "ArrowDown") {
          event.preventDefault();
          setActiveIndex((idx) => (idx + 1) % flatSuggestions.length);
          return;
        }
        if (event.key === "ArrowUp") {
          event.preventDefault();
          setActiveIndex((idx) => (idx - 1 + flatSuggestions.length) % flatSuggestions.length);
          return;
        }
        if ((event.key === "Enter" || event.key === "Tab") && !event.nativeEvent.isComposing) {
          event.preventDefault();
          const chosen = flatSuggestions[activeIndex] ?? flatSuggestions[0];
          if (chosen) applyCompletion(chosen.key);
          return;
        }
        if (event.key === "Escape") {
          event.preventDefault();
          event.stopPropagation();
          setTrigger(null);
          return;
        }
      }
      if (event.key === "Escape" && previewToken) {
        event.preventDefault();
        event.stopPropagation();
        setPreviewToken(null);
        return;
      }
      onKeyDown?.(event);
    };

    const handleInputMouseMove = (event: MouseEvent<HTMLInputElement>) => {
      if (!showBackdrop || !backdropRef.current || (trigger && flatSuggestions.length > 0)) {
        return;
      }
      const marks = backdropRef.current.querySelectorAll<HTMLElement>("[data-var-name]");
      for (const mark of marks) {
        const rect = mark.getBoundingClientRect();
        if (rect.width === 0 && rect.height === 0) continue;
        if (
          event.clientX >= rect.left &&
          event.clientX <= rect.right &&
          event.clientY >= rect.top &&
          event.clientY <= rect.bottom
        ) {
          const varName = mark.dataset.varName;
          const varStart = Number.parseInt(mark.dataset.varStart ?? "0", 10);
          if (varName) {
            if (previewToken?.name !== varName || previewToken.start !== varStart) {
              openPreviewForToken({ name: varName, start: varStart });
            } else {
              clearCloseTimer();
            }
          }
          return;
        }
      }
      if (previewToken) {
        scheduleClosePreview();
      }
    };

    const activeClassified = useMemo(() => {
      if (!previewToken || !variableScope) return null;
      return classifyVariableToken(previewToken.name, variableScope, fieldSecret);
    }, [fieldSecret, previewToken, variableScope]);

    const autocompleteVisible = Boolean(trigger && flatSuggestions.length > 0);

    return (
      <div
        ref={wrapperRef}
        className={`var-input-wrapper${wrapperClassName ? ` ${wrapperClassName}` : ""}${
          hasMissing ? " has-missing-var" : ""
        }${showBackdrop ? " has-inline-vars" : ""}`}
        onMouseLeave={() => {
          if (previewToken) {
            scheduleClosePreview();
          }
        }}
      >
        <div className="var-input-field">
          {showBackdrop && (
            <div ref={backdropRef} className="var-input-backdrop" data-testid="var-inline-backdrop">
              <div ref={backdropContentRef} className="var-input-backdrop-content">
                {tokens.map((token) => {
                  if (token.type !== "variable" || !token.name) {
                    return (
                      <span key={`t-${token.start}`} className="var-inline-text">
                        {token.text}
                      </span>
                    );
                  }
                  const classified = classifyVariableToken(token.name, variableScope, fieldSecret);
                  return (
                    <mark
                      key={`v-${token.start}-${token.name}`}
                      className={`var-inline-token ${classified.status}`}
                      data-testid={`var-token-${token.name}`}
                      data-var-name={token.name}
                      data-var-start={token.start}
                      data-var-status={classified.status}
                      data-var-secret={classified.secret ? "true" : "false"}
                      onMouseEnter={() => openPreviewForToken({ name: token.name!, start: token.start })}
                      onMouseLeave={() => scheduleClosePreview()}
                    >
                      {token.text}
                    </mark>
                  );
                })}
              </div>
            </div>
          )}

          <input
            ref={setRefs}
            id={id}
            name={name}
            type={type}
            className={`var-input-native${showBackdrop ? " has-backdrop" : ""}${
              className ? ` ${className}` : ""
            }`}
            aria-label={ariaLabel}
            value={value}
            placeholder={placeholder}
            readOnly={readOnly}
            disabled={disabled}
            autoFocus={autoFocus}
            autoComplete={autoComplete}
            spellCheck={spellCheck}
            list={list}
            onCompositionStart={() => setIsComposing(true)}
            onCompositionEnd={(event) => {
              setIsComposing(false);
              updateTriggerFromInput(event.currentTarget.value, event.currentTarget.selectionStart);
            }}
            onChange={(event) => {
              const nextValue = event.target.value;
              onChange(nextValue);
              updateTriggerFromInput(nextValue, event.target.selectionStart);
              syncBackdropScroll();
            }}
            onScroll={syncBackdropScroll}
            onMouseMove={handleInputMouseMove}
            onKeyUp={(event) => {
              syncBackdropScroll();
              if (
                event.key === "ArrowDown" ||
                event.key === "ArrowUp" ||
                event.key === "Escape" ||
                event.key === "Enter" ||
                event.key === "Tab"
              ) {
                return;
              }
              const nextVal = event.currentTarget.value;
              const pos = event.currentTarget.selectionStart;
              if (trigger) {
                updateTriggerFromInput(nextVal, pos);
              } else {
                updateCursorPreview(nextVal, pos);
              }
            }}
            onClick={(event) => {
              const nextVal = event.currentTarget.value;
              const pos = event.currentTarget.selectionStart;
              setTrigger(null);
              updateCursorPreview(nextVal, pos);
              syncBackdropScroll();
            }}
            onSelect={(event) => {
              if (document.activeElement === event.currentTarget && !trigger) {
                const nextVal = event.currentTarget.value;
                const pos = event.currentTarget.selectionStart;
                updateCursorPreview(nextVal, pos);
              }
            }}
            onKeyDown={handleKeyDown}
            onPaste={onPaste}
            onFocus={(event) => {
              onFocus?.(event);
            }}
            onBlur={(event) => {
              if (!wrapperRef.current?.contains(event.relatedTarget as Node | null)) {
                setTrigger(null);
                setPreviewToken(null);
              }
              onBlur?.(event);
            }}
          />
        </div>

        {autocompleteVisible && (
          <div
            className="var-autocomplete"
            role="listbox"
            aria-label="变量补全"
            data-testid="variable-autocomplete"
          >
            {scopeSuggestions.length > 0 && (
              <div
                className="var-ac-group"
                role="group"
                aria-label="当前作用域变量"
                data-testid="var-ac-group-scope"
              >
                <div className="var-ac-group-title">当前作用域变量</div>
                {scopeSuggestions.map((entry, idx) => {
                  const preview = getSafePreviewValue(entry, fieldSecret);
                  return (
                    <button
                      key={`scope:${entry.sourceKind}:${entry.key}`}
                      type="button"
                      role="option"
                      aria-selected={idx === activeIndex}
                      className={`var-autocomplete-item${idx === activeIndex ? " active" : ""}`}
                      onMouseEnter={() => setActiveIndex(idx)}
                      onMouseDown={(event) => {
                        event.preventDefault();
                        applyCompletion(entry.key);
                      }}
                    >
                      <span className="var-ac-main">
                        <code className="var-ac-name">{`{{${entry.key}}}`}</code>
                        <span className={`var-source-pill ${entry.sourceKind}`}>
                          {sourceKindShortLabel(entry.sourceKind)}
                        </span>
                        {preview.redacted && (
                          <span className="var-secret-pill">
                            <Lock size={9} strokeWidth={2.1} aria-hidden="true" />
                            敏感
                          </span>
                        )}
                      </span>
                      <span
                        className="var-ac-preview"
                        title={preview.redacted ? "敏感变量已脱敏" : preview.text}
                      >
                        {preview.text}
                      </span>
                    </button>
                  );
                })}
              </div>
            )}

            {dynamicSuggestions.length > 0 && (
              <div
                className="var-ac-group"
                role="group"
                aria-label="内置动态变量"
                data-testid="var-ac-group-dynamic"
              >
                <div className="var-ac-group-title">
                  <Sparkles size={11} strokeWidth={2} aria-hidden="true" />
                  内置动态变量
                </div>
                {dynamicSuggestions.map((entry, dynIdx) => {
                  const flatIdx = scopeSuggestions.length + dynIdx;
                  return (
                    <button
                      key={`dynamic:${entry.key}`}
                      type="button"
                      role="option"
                      aria-selected={flatIdx === activeIndex}
                      className={`var-autocomplete-item${flatIdx === activeIndex ? " active" : ""}`}
                      onMouseEnter={() => setActiveIndex(flatIdx)}
                      onMouseDown={(event) => {
                        event.preventDefault();
                        applyCompletion(entry.key);
                      }}
                    >
                      <span className="var-ac-main">
                        <code className="var-ac-name dynamic">{`{{${entry.key}}}`}</code>
                        <span className="var-source-pill dynamic">动态</span>
                      </span>
                      <span className="var-ac-preview" title={entry.description}>
                        {entry.label}
                      </span>
                    </button>
                  );
                })}
              </div>
            )}
          </div>
        )}

        {!autocompleteVisible && activeClassified && previewToken && (
          <VariablePreviewPopover
            classified={activeClassified}
            fieldSecret={fieldSecret}
            onAddMissingVariable={onAddMissingVariable}
            canAddToEnvironment={canAddToEnvironment}
            canAddToCollection={canAddToCollection}
            onClose={() => setPreviewToken(null)}
            onMouseEnter={clearCloseTimer}
            onMouseLeave={scheduleClosePreview}
            style={previewToken.popoverStyle}
          />
        )}
      </div>
    );
  },
);
