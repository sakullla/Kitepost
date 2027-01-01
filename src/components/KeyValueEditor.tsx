import { useEffect, useId, useRef, useState } from "react";
import {
  ArrowDown,
  ArrowUp,
  Eye,
  EyeOff,
  FileCode2,
  GripVertical,
  Lock,
  Trash2,
} from "lucide-react";

import { maskValue } from "../lib";
import type { Param, Variable } from "../types";
import type { ResolvedVariable } from "../variables";
import { VariableInput } from "./VariableInput";

export const COMMON_HEADER_NAMES: readonly string[] = [
  "Accept",
  "Accept-Encoding",
  "Accept-Language",
  "Authorization",
  "Cache-Control",
  "Content-Type",
  "Cookie",
  "If-Match",
  "If-None-Match",
  "Origin",
  "Pragma",
  "Referer",
  "User-Agent",
  "X-API-Key",
  "X-Correlation-Id",
  "X-Request-Id",
  "X-Requested-With",
];

export const COMMON_HEADER_VALUES: Record<string, readonly string[]> = {
  "content-type": [
    "application/json",
    "application/json; charset=utf-8",
    "application/xml",
    "text/xml",
    "text/html",
    "text/plain",
    "application/x-www-form-urlencoded",
    "multipart/form-data",
    "application/octet-stream",
  ],
  accept: [
    "application/json",
    "*/*",
    "text/html",
    "application/xml",
    "text/plain",
    "image/png, image/webp, */*",
  ],
  authorization: ["Bearer {{token}}", "Basic {{credentials}}"],
  "cache-control": ["no-cache", "no-store", "max-age=0", "max-age=3600"],
  "accept-encoding": ["gzip, deflate, br", "identity"],
  "accept-language": ["zh-CN,zh;q=0.9,en;q=0.8", "en-US,en;q=0.9"],
  "user-agent": ["Kitepost/0.1", "Mozilla/5.0"],
  "x-requested-with": ["XMLHttpRequest"],
};

const MASK_PLACEHOLDER = maskValue("");

export interface KeyValueRow {
  key: string;
  value: string;
  enabled: boolean;
  secret: boolean;
}

function isBlankRow(row: KeyValueRow): boolean {
  return row.key === "" && row.value === "" && row.enabled && !row.secret;
}

export function serializeBulkText(
  rows: KeyValueRow[],
  separator: ":" | "=",
  revealedIndices: Set<number>,
): string {
  const lines: string[] = [];
  for (let originalIndex = 0; originalIndex < rows.length; originalIndex += 1) {
    const row = rows[originalIndex];
    if (row.key === "" && row.value === "") continue;
    const value =
      row.secret && !revealedIndices.has(originalIndex) ? MASK_PLACEHOLDER : row.value;
    const prefix = row.enabled ? "" : "// ";
    lines.push(
      separator === ":" ? `${prefix}${row.key}: ${value}` : `${prefix}${row.key}=${value}`,
    );
  }
  return lines.join("\n");
}

export function parseBulkText(
  text: string,
  separator: ":" | "=",
  previousRows: KeyValueRow[],
): KeyValueRow[] {
  const previousPool = new Map<string, KeyValueRow[]>();
  for (const row of previousRows) {
    const list = previousPool.get(row.key) ?? [];
    list.push(row);
    previousPool.set(row.key, list);
  }

  const out: KeyValueRow[] = [];
  for (const rawLine of text.split(/\r?\n/)) {
    const trimmed = rawLine.trim();
    if (!trimmed) continue;

    let enabled = true;
    let content = trimmed;
    if (content.startsWith("//")) {
      enabled = false;
      content = content.slice(2).trim();
    } else if (content.startsWith("#")) {
      enabled = false;
      content = content.slice(1).trim();
    }
    if (!content) continue;

    let splitIdx = content.indexOf(separator);
    if (splitIdx < 0) {
      const alt = separator === ":" ? "=" : ":";
      splitIdx = content.indexOf(alt);
    }

    let key: string;
    let parsedValue: string;
    if (splitIdx >= 0) {
      key = content.slice(0, splitIdx).trim();
      parsedValue = content.slice(splitIdx + 1).trimStart();
    } else {
      key = content;
      parsedValue = "";
    }

    const candidates = previousPool.get(key);
    let matched: KeyValueRow | undefined;
    if (candidates && candidates.length > 0) {
      if (parsedValue === MASK_PLACEHOLDER) {
        const secretIdx = candidates.findIndex((row) => row.secret);
        matched = secretIdx >= 0 ? candidates.splice(secretIdx, 1)[0] : candidates.shift();
      } else {
        const exactIdx = candidates.findIndex((row) => row.value === parsedValue);
        matched = exactIdx >= 0 ? candidates.splice(exactIdx, 1)[0] : candidates.shift();
      }
    }
    const secret = matched?.secret ?? false;
    // Never overwrite a masked secret row with the mask glyphs.
    const value =
      secret && parsedValue === MASK_PLACEHOLDER && matched ? matched.value : parsedValue;

    out.push({ key, value, enabled, secret });
  }
  return out;
}

interface BaseKvEditorProps<T extends KeyValueRow> {
  items: T[];
  onChange: (items: T[]) => void;
  kindLabel: string;
  keyHeader: string;
  valueHeader: string;
  keyPlaceholder: string;
  valuePlaceholder: string;
  emptyText: string;
  bulkSeparator: ":" | "=";
  suggestHeaders?: boolean;
  variableScope?: Map<string, ResolvedVariable>;
  onAddMissingVariable?: (name: string, target: "environment" | "collection") => void;
  canAddToEnvironment?: boolean;
  canAddToCollection?: boolean;
  filterQuery?: string;
  allowBulkEdit?: boolean;
  allowReorder?: boolean;
  allowGhostRow?: boolean;
  allowDelete?: boolean;
  keyReadOnly?: boolean;
  keyPrefix?: string;
  showEnableToggle?: boolean;
  highlightEmptyValue?: boolean;
}

function BaseKeyValueEditor<T extends KeyValueRow>({
  items,
  onChange,
  kindLabel,
  keyHeader,
  valueHeader,
  keyPlaceholder,
  valuePlaceholder,
  emptyText,
  bulkSeparator,
  suggestHeaders = false,
  variableScope,
  onAddMissingVariable,
  canAddToEnvironment = true,
  canAddToCollection = false,
  filterQuery = "",
  allowBulkEdit = true,
  allowReorder = true,
  allowGhostRow = true,
  allowDelete = true,
  keyReadOnly = false,
  keyPrefix,
  showEnableToggle = true,
  highlightEmptyValue = false,
}: BaseKvEditorProps<T>) {
  const idPrefix = useId();
  const nextRowIdRef = useRef(1);
  const rowIdsRef = useRef<string[]>([]);
  const ghostRowIdRef = useRef<string>(`row-ghost-${nextRowIdRef.current++}`);
  const localMutationRef = useRef(false);

  // Keep stable internal row IDs aligned with `items` length so reveal state
  // strictly follows row identity across reorder, insert, and delete.
  while (rowIdsRef.current.length < items.length) {
    rowIdsRef.current.push(`row-${nextRowIdRef.current++}`);
  }
  if (rowIdsRef.current.length > items.length) {
    rowIdsRef.current = rowIdsRef.current.slice(0, items.length);
  }
  const rowIds = rowIdsRef.current;

  const [revealedIds, setRevealedIds] = useState<Set<string>>(() => new Set());
  const [bulkMode, setBulkMode] = useState(false);
  const [bulkText, setBulkText] = useState("");
  const [dragIndex, setDragIndex] = useState<number | null>(null);
  const [dragOverIndex, setDragOverIndex] = useState<number | null>(null);

  // If `items` is replaced externally (e.g. URL <-> Query sync or cURL paste),
  // reset revealed secrets so reveal state never leaks onto a different row.
  useEffect(() => {
    if (localMutationRef.current) {
      localMutationRef.current = false;
      return;
    }
    setRevealedIds((current) => (current.size > 0 ? new Set() : current));
  }, [items]);

  const commitChange = (nextItems: T[]) => {
    localMutationRef.current = true;
    onChange(nextItems);
  };

  const isRowRevealed = (index: number) => revealedIds.has(rowIds[index]);

  const update = (index: number, patch: Partial<KeyValueRow>) => {
    const rowId = rowIds[index];
    if (patch.secret !== undefined && rowId) {
      // Re-marking a row as secret always returns it to the masked state.
      setRevealedIds((current) => {
        if (!current.has(rowId)) return current;
        const next = new Set(current);
        next.delete(rowId);
        return next;
      });
    }
    commitChange(items.map((item, i) => (i === index ? ({ ...item, ...patch } as T) : item)));
  };

  const updateGhostRow = (patch: Partial<KeyValueRow>) => {
    const nextRow: KeyValueRow = {
      key: patch.key ?? "",
      value: patch.value ?? "",
      enabled: patch.enabled ?? true,
      secret: patch.secret ?? false,
    };
    if (isBlankRow(nextRow)) return;
    // Promote the ghost row's React key to the newly created row so the active
    // <input> DOM node keeps focus and caret position without interruption.
    const promotedId = ghostRowIdRef.current;
    ghostRowIdRef.current = `row-ghost-${nextRowIdRef.current++}`;
    rowIdsRef.current = [...rowIds, promotedId];
    commitChange([...items, nextRow as T]);
  };

  const toggleRevealed = (index: number) => {
    const rowId = rowIds[index];
    if (!rowId) return;
    setRevealedIds((current) => {
      const next = new Set(current);
      if (next.has(rowId)) next.delete(rowId);
      else next.add(rowId);
      return next;
    });
  };

  const removeAt = (index: number) => {
    const removedId = rowIds[index];
    rowIdsRef.current = rowIds.filter((_, i) => i !== index);
    if (removedId) {
      setRevealedIds((current) => {
        if (!current.has(removedId)) return current;
        const next = new Set(current);
        next.delete(removedId);
        return next;
      });
    }
    commitChange(items.filter((_, i) => i !== index));
  };

  const moveRow = (fromIndex: number, toIndex: number) => {
    if (
      fromIndex === toIndex ||
      fromIndex < 0 ||
      toIndex < 0 ||
      fromIndex >= items.length ||
      toIndex >= items.length
    ) {
      return;
    }
    const nextIds = rowIds.slice();
    const [movedId] = nextIds.splice(fromIndex, 1);
    nextIds.splice(toIndex, 0, movedId);
    rowIdsRef.current = nextIds;

    const nextItems = items.slice();
    const [movedItem] = nextItems.splice(fromIndex, 1);
    nextItems.splice(toIndex, 0, movedItem);
    commitChange(nextItems);
  };

  const enterBulkMode = () => {
    const revealedIndices = new Set<number>();
    items.forEach((_, idx) => {
      if (isRowRevealed(idx)) revealedIndices.add(idx);
    });
    setBulkText(serializeBulkText(items, bulkSeparator, revealedIndices));
    setBulkMode(true);
  };

  const exitBulkMode = (apply: boolean) => {
    if (apply) {
      const parsed = parseBulkText(bulkText, bulkSeparator, items) as T[];
      // Reset row IDs & revealed set when applying bulk edits so no stale reveal leaks.
      rowIdsRef.current = parsed.map(() => `row-${nextRowIdRef.current++}`);
      setRevealedIds(new Set());
      commitChange(parsed);
    }
    setBulkMode(false);
  };

  const needle = filterQuery.trim().toLowerCase();
  const visibleEntries = items
    .map((item, index) => ({ item, index, rowId: rowIds[index] }))
    .filter(({ item, index }) => {
      if (!needle) return true;
      if (item.key.toLowerCase().includes(needle)) return true;
      // Never search inside unrevealed secret values to prevent oracle leakage.
      if (!item.secret || isRowRevealed(index)) {
        return item.value.toLowerCase().includes(needle);
      }
      return false;
    });

  const hasTrailingEmptyRow = items.length > 0 && isBlankRow(items[items.length - 1]);
  const showGhostRow = allowGhostRow && !needle && !hasTrailingEmptyRow;
  const ghostIndex = items.length;
  const hasActionsCol = allowReorder || allowDelete;

  const headerNameListId = `${idPrefix}-header-names`;

  return (
    <div className="kv-editor">
      {suggestHeaders && (
        <datalist id={headerNameListId}>
          {COMMON_HEADER_NAMES.map((name) => (
            <option key={name} value={name} />
          ))}
        </datalist>
      )}

      {allowBulkEdit && (
        <div className="kv-toolbar">
          <div className="kv-toolbar-spacer" />
          {bulkMode ? (
            <div className="button-row">
              <button
                type="button"
                className="primary-button small"
                onClick={() => exitBulkMode(true)}
              >
                应用并返回表格
              </button>
              <button
                type="button"
                className="secondary-button small"
                onClick={() => exitBulkMode(false)}
              >
                取消批量编辑
              </button>
            </div>
          ) : (
            <button
              type="button"
              className="kv-bulk-trigger"
              aria-label={`批量编辑${kindLabel}`}
              onClick={enterBulkMode}
            >
              <FileCode2 size={13} strokeWidth={1.8} aria-hidden="true" />
              批量编辑
            </button>
          )}
        </div>
      )}

      {bulkMode ? (
        <div className="kv-bulk-editor">
          <textarea
            className="code-textarea kv-bulk-textarea"
            aria-label={`批量编辑${kindLabel}文本`}
            rows={8}
            spellCheck={false}
            value={bulkText}
            placeholder={
              bulkSeparator === ":"
                ? "每行一条，例如：\nContent-Type: application/json\n// X-Disabled: 1"
                : "每行一条，例如：\npage=1\n// debug=true"
            }
            onChange={(event) => setBulkText(event.target.value)}
          />
          <p className="hint">
            每行一条，使用 <code>{bulkSeparator === ":" ? "Key: Value" : "key=value"}</code>
            ，以 <code>//</code> 开头表示禁用；未显式显示的敏感项保持遮罩不变。
          </p>
        </div>
      ) : (
        <>
          {!allowGhostRow && items.length === 0 && <p className="muted">{emptyText}</p>}
          {items.length > 0 && visibleEntries.length === 0 && (
            <p className="muted">没有匹配的{kindLabel}</p>
          )}
          {(visibleEntries.length > 0 || showGhostRow) && (
            <table className="kv-table kv-ghost-grid">
              <thead>
                <tr>
                  {allowReorder && <th className="kv-col-drag" aria-label="排序" />}
                  {showEnableToggle && <th className="kv-col-check">启用</th>}
                  <th>{keyHeader}</th>
                  <th>{valueHeader}</th>
                  <th className="kv-col-check">敏感</th>
                  {hasActionsCol && <th className="kv-col-actions">操作</th>}
                </tr>
              </thead>
              <tbody>
                {[
                  ...visibleEntries.map(({ item, index, rowId }) => {
                  const masked = item.secret && !isRowRevealed(index);
                  const valueSuggestions = suggestHeaders
                    ? COMMON_HEADER_VALUES[item.key.trim().toLowerCase()]
                    : undefined;
                  const valueListId = valueSuggestions ? `${idPrefix}-val-${rowId}` : undefined;
                  const canReorderThisRow = allowReorder && !needle;
                  const valueMissing = highlightEmptyValue && item.value.trim() === "";

                  return (
                    <tr
                      key={rowId}
                      className={`kv-row${!item.enabled ? " kv-row-disabled" : ""}${
                        dragOverIndex === index && dragIndex !== index ? " kv-row-drag-over" : ""
                      }`}
                      draggable={canReorderThisRow}
                      onDragStart={(event) => {
                        if (!canReorderThisRow) return;
                        setDragIndex(index);
                        event.dataTransfer.effectAllowed = "move";
                        event.dataTransfer.setData("text/plain", String(index));
                      }}
                      onDragOver={(event) => {
                        if (!canReorderThisRow || dragIndex === null) return;
                        event.preventDefault();
                        event.dataTransfer.dropEffect = "move";
                        if (dragOverIndex !== index) setDragOverIndex(index);
                      }}
                      onDrop={(event) => {
                        if (!canReorderThisRow) return;
                        event.preventDefault();
                        const from =
                          dragIndex ?? Number.parseInt(event.dataTransfer.getData("text/plain"), 10);
                        setDragIndex(null);
                        setDragOverIndex(null);
                        if (Number.isInteger(from)) {
                          moveRow(from, index);
                        }
                      }}
                      onDragEnd={() => {
                        setDragIndex(null);
                        setDragOverIndex(null);
                      }}
                    >
                      {allowReorder && (
                        <td className="kv-drag-cell">
                          <span
                            className="kv-drag-handle kv-row-hover-reveal"
                            title={canReorderThisRow ? "拖拽调整顺序" : "清空搜索后可排序"}
                            aria-hidden="true"
                          >
                            <GripVertical size={13} strokeWidth={1.75} />
                          </span>
                        </td>
                      )}
                      {showEnableToggle && (
                        <td className="kv-check-cell">
                          <input
                            type="checkbox"
                            aria-label={`启用${kindLabel} ${index + 1}`}
                            checked={item.enabled}
                            onChange={(event) => update(index, { enabled: event.target.checked })}
                          />
                        </td>
                      )}
                      <td className="kv-key-cell">
                        {keyReadOnly ? (
                          <div className="kv-readonly-key">
                            {keyPrefix && <span className="kv-key-prefix">{keyPrefix}</span>}
                            <input
                              aria-label={`${kindLabel}名 ${index + 1}`}
                              value={item.key}
                              readOnly
                              className="kv-grid-input kv-readonly-key-input"
                            />
                          </div>
                        ) : variableScope ? (
                          <VariableInput
                            aria-label={`${kindLabel}名 ${index + 1}`}
                            className="kv-grid-input"
                            value={item.key}
                            placeholder={keyPlaceholder}
                            list={suggestHeaders ? headerNameListId : undefined}
                            variableScope={variableScope}
                            onAddMissingVariable={onAddMissingVariable}
                            canAddToEnvironment={canAddToEnvironment}
                            canAddToCollection={canAddToCollection}
                            onChange={(val) => update(index, { key: val })}
                          />
                        ) : (
                          <input
                            aria-label={`${kindLabel}名 ${index + 1}`}
                            className="kv-grid-input"
                            value={item.key}
                            placeholder={keyPlaceholder}
                            list={suggestHeaders ? headerNameListId : undefined}
                            onChange={(event) => update(index, { key: event.target.value })}
                          />
                        )}
                      </td>
                      <td className={`kv-value-cell${valueMissing ? " kv-value-required" : ""}`}>
                        {valueListId && valueSuggestions && (
                          <datalist id={valueListId}>
                            {valueSuggestions.map((option) => (
                              <option key={option} value={option} />
                            ))}
                          </datalist>
                        )}
                        <div className="kv-value-inline">
                          {variableScope && !masked ? (
                            <VariableInput
                              aria-label={`${kindLabel}值 ${index + 1}`}
                              className="kv-grid-input"
                              value={item.value}
                              placeholder={valuePlaceholder}
                              list={valueListId}
                              fieldSecret={item.secret}
                              variableScope={variableScope}
                              onAddMissingVariable={onAddMissingVariable}
                              canAddToEnvironment={canAddToEnvironment}
                              canAddToCollection={canAddToCollection}
                              onChange={(val) => update(index, { value: val })}
                            />
                          ) : (
                            <input
                              aria-label={`${kindLabel}值 ${index + 1}`}
                              className="kv-grid-input"
                              value={masked ? maskValue(item.value) : item.value}
                              readOnly={masked}
                              placeholder={valuePlaceholder}
                              list={!masked ? valueListId : undefined}
                              onChange={(event) => update(index, { value: event.target.value })}
                            />
                          )}
                          {item.secret && (
                            <button
                              type="button"
                              className="kv-secret-reveal-btn"
                              aria-label={`${masked ? "显示" : "隐藏"}${kindLabel}值 ${index + 1}`}
                              title={masked ? "显示敏感值" : "隐藏敏感值"}
                              onClick={() => toggleRevealed(index)}
                            >
                              {masked ? (
                                <Eye size={13} strokeWidth={1.8} aria-hidden="true" />
                              ) : (
                                <EyeOff size={13} strokeWidth={1.8} aria-hidden="true" />
                              )}
                              <span>{masked ? "显示" : "隐藏"}</span>
                            </button>
                          )}
                        </div>
                      </td>
                      <td className="kv-check-cell">
                        <label
                          className={`kv-secret-check-wrap${item.secret ? " is-secret" : " kv-row-hover-reveal"}`}
                          title="标记为敏感项（日志与导出默认脱敏）"
                        >
                          <input
                            type="checkbox"
                            aria-label={`敏感${kindLabel} ${index + 1}`}
                            checked={item.secret}
                            onChange={(event) => update(index, { secret: event.target.checked })}
                          />
                          {item.secret && (
                            <Lock size={11} strokeWidth={2} className="kv-secret-lock-icon" aria-hidden="true" />
                          )}
                        </label>
                      </td>
                      {hasActionsCol && (
                        <td className="kv-actions-cell">
                          <div className="kv-actions-inline kv-row-hover-reveal">
                            {allowReorder && (
                              <>
                                <button
                                  type="button"
                                  className="icon-mini-button"
                                  aria-label={`上移${kindLabel} ${index + 1}`}
                                  title="上移"
                                  disabled={!canReorderThisRow || index === 0}
                                  onClick={() => moveRow(index, index - 1)}
                                >
                                  <ArrowUp size={12} strokeWidth={1.9} aria-hidden="true" />
                                </button>
                                <button
                                  type="button"
                                  className="icon-mini-button"
                                  aria-label={`下移${kindLabel} ${index + 1}`}
                                  title="下移"
                                  disabled={!canReorderThisRow || index === items.length - 1}
                                  onClick={() => moveRow(index, index + 1)}
                                >
                                  <ArrowDown size={12} strokeWidth={1.9} aria-hidden="true" />
                                </button>
                              </>
                            )}
                            {allowDelete && (
                              <button
                                type="button"
                                className="icon-mini-button danger"
                                aria-label={`删除${kindLabel} ${index + 1}`}
                                title="删除"
                                onClick={() => removeAt(index)}
                              >
                                <Trash2 size={12} strokeWidth={1.9} aria-hidden="true" />
                              </button>
                            )}
                          </div>
                        </td>
                      )}
                    </tr>
                  );
                }),
                ...(showGhostRow
                  ? [
                      <tr
                        key={ghostRowIdRef.current}
                        className="kv-row kv-ghost-row"
                        data-testid="kv-ghost-row"
                      >
                        {allowReorder && <td className="kv-drag-cell" />}
                        {showEnableToggle && (
                          <td className="kv-check-cell">
                            <input
                              type="checkbox"
                              tabIndex={-1}
                              aria-label={`启用${kindLabel} ${ghostIndex + 1}`}
                              checked
                              disabled
                            />
                          </td>
                        )}
                        <td className="kv-key-cell">
                          {variableScope ? (
                            <VariableInput
                              aria-label={`${kindLabel}名 ${ghostIndex + 1}`}
                              className="kv-grid-input"
                              value=""
                              placeholder={`输入${keyPlaceholder}自动新增…`}
                              list={suggestHeaders ? headerNameListId : undefined}
                              variableScope={variableScope}
                              onAddMissingVariable={onAddMissingVariable}
                              canAddToEnvironment={canAddToEnvironment}
                              canAddToCollection={canAddToCollection}
                              onChange={(val) => updateGhostRow({ key: val })}
                            />
                          ) : (
                            <input
                              aria-label={`${kindLabel}名 ${ghostIndex + 1}`}
                              className="kv-grid-input"
                              value=""
                              placeholder={`输入${keyPlaceholder}自动新增…`}
                              list={suggestHeaders ? headerNameListId : undefined}
                              onChange={(event) => updateGhostRow({ key: event.target.value })}
                            />
                          )}
                        </td>
                        <td className="kv-value-cell">
                          <div className="kv-value-inline">
                            {variableScope ? (
                              <VariableInput
                                aria-label={`${kindLabel}值 ${ghostIndex + 1}`}
                                className="kv-grid-input"
                                value=""
                                placeholder={valuePlaceholder}
                                variableScope={variableScope}
                                onAddMissingVariable={onAddMissingVariable}
                                canAddToEnvironment={canAddToEnvironment}
                                canAddToCollection={canAddToCollection}
                                onChange={(val) => updateGhostRow({ value: val })}
                              />
                            ) : (
                              <input
                                aria-label={`${kindLabel}值 ${ghostIndex + 1}`}
                                className="kv-grid-input"
                                value=""
                                placeholder={valuePlaceholder}
                                onChange={(event) => updateGhostRow({ value: event.target.value })}
                              />
                            )}
                          </div>
                        </td>
                        <td className="kv-check-cell" />
                        {hasActionsCol && <td className="kv-actions-cell" />}
                      </tr>,
                    ]
                  : []),
                ]}
              </tbody>
            </table>
          )}
        </>
      )}
    </div>
  );
}

interface ParamListEditorProps {
  params: Param[];
  onChange: (params: Param[]) => void;
  kindLabel: string;
  emptyText?: string;
  suggestHeaders?: boolean;
  bulkSeparator?: ":" | "=";
  variableScope?: Map<string, ResolvedVariable>;
  onAddMissingVariable?: (name: string, target: "environment" | "collection") => void;
  canAddToEnvironment?: boolean;
  canAddToCollection?: boolean;
}

export function ParamListEditor({
  params,
  onChange,
  kindLabel,
  emptyText,
  suggestHeaders = false,
  bulkSeparator,
  variableScope,
  onAddMissingVariable,
  canAddToEnvironment,
  canAddToCollection,
}: ParamListEditorProps) {
  return (
    <BaseKeyValueEditor
      items={params}
      onChange={onChange}
      kindLabel={kindLabel}
      keyHeader="名称"
      valueHeader="值"
      keyPlaceholder="名称"
      valuePlaceholder="值"
      emptyText={emptyText ?? `暂无${kindLabel}`}
      bulkSeparator={bulkSeparator ?? (suggestHeaders ? ":" : "=")}
      suggestHeaders={suggestHeaders}
      variableScope={variableScope}
      onAddMissingVariable={onAddMissingVariable}
      canAddToEnvironment={canAddToEnvironment}
      canAddToCollection={canAddToCollection}
    />
  );
}

interface PathParamListEditorProps {
  params: Param[];
  onChange: (params: Param[]) => void;
  variableScope?: Map<string, ResolvedVariable>;
  onAddMissingVariable?: (name: string, target: "environment" | "collection") => void;
  canAddToEnvironment?: boolean;
  canAddToCollection?: boolean;
}

export function PathParamListEditor({
  params,
  onChange,
  variableScope,
  onAddMissingVariable,
  canAddToEnvironment,
  canAddToCollection,
}: PathParamListEditorProps) {
  const normalizedParams = params.some((item) => !item.enabled)
    ? params.map((item) => (item.enabled ? item : { ...item, enabled: true }))
    : params;
  return (
    <BaseKeyValueEditor
      items={normalizedParams}
      onChange={(next) =>
        onChange(next.map((item) => (item.enabled ? item : { ...item, enabled: true })))
      }
      kindLabel="路径参数"
      keyHeader="路径占位符"
      valueHeader="参数值"
      keyPlaceholder="参数名"
      valuePlaceholder="填写路径值或 {{变量}}（必填）"
      emptyText="URL 中未检测到 :param 路径参数"
      bulkSeparator="="
      allowBulkEdit={false}
      allowReorder={false}
      allowGhostRow={false}
      allowDelete={false}
      keyReadOnly
      keyPrefix=":"
      showEnableToggle={false}
      highlightEmptyValue
      variableScope={variableScope}
      onAddMissingVariable={onAddMissingVariable}
      canAddToEnvironment={canAddToEnvironment}
      canAddToCollection={canAddToCollection}
    />
  );
}

interface VariablesEditorProps {
  variables: Variable[];
  onChange: (variables: Variable[]) => void;
  filterQuery?: string;
  allowBulkEdit?: boolean;
}

export function VariablesEditor({
  variables,
  onChange,
  filterQuery,
  allowBulkEdit = true,
}: VariablesEditorProps) {
  return (
    <BaseKeyValueEditor
      items={variables}
      onChange={onChange}
      kindLabel="变量"
      keyHeader="变量名"
      valueHeader="变量值"
      keyPlaceholder="变量名"
      valuePlaceholder="变量值"
      emptyText="暂无变量"
      bulkSeparator="="
      filterQuery={filterQuery}
      allowBulkEdit={allowBulkEdit}
    />
  );
}
