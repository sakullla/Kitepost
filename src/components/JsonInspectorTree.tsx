import { useEffect, useState } from "react";
import {
  Check,
  ChevronDown,
  ChevronRight,
  Copy,
  FlaskConical,
  KeyRound,
  Route,
  Variable as VariableIcon,
  X,
} from "lucide-react";

import type { Environment } from "../types";
import {
  formatJsonPathSegment,
  suggestVariableNameFromPath,
  type JsonPathMatch,
} from "../utils/jsonPath";
import { SelectMenu, type SelectOption } from "./ui/SelectMenu";

interface JsonInspectorTreeProps {
  data: unknown;
  filteredMatches?: JsonPathMatch[] | null;
  environments?: Environment[];
  activeEnvironmentId?: string | null;
  onExtractVariable?: (
    varName: string,
    value: string,
    options: { secret: boolean; environmentId?: string | null },
  ) => Promise<boolean> | boolean | void;
  onGenerateAssertion?: (jsonPath: string, value: unknown) => void;
  onOpenEnvironments?: () => void;
  onNotify?: (kind: "info" | "success" | "error", message: string) => void;
}

interface ExtractDraft {
  path: string;
  rawValue: string;
  varName: string;
  secret: boolean;
  targetEnvId: string;
}

function serializeCopyValue(value: unknown): string {
  if (typeof value === "string") return value;
  if (value === undefined) return "";
  try {
    return JSON.stringify(value, null, 2);
  } catch {
    return String(value);
  }
}

function primitiveClass(value: unknown): string {
  if (value === null) return "json-val-null";
  if (typeof value === "string") return "json-val-string";
  if (typeof value === "number") return "json-val-number";
  if (typeof value === "boolean") return "json-val-boolean";
  return "";
}

function formatPrimitivePreview(value: unknown): string {
  if (value === null) return "null";
  if (typeof value === "string") {
    return JSON.stringify(value.length > 160 ? `${value.slice(0, 160)}…` : value);
  }
  return String(value);
}

interface TreeNodeProps {
  label: string | null;
  value: unknown;
  path: string;
  depth: number;
  expandedPaths: Set<string>;
  onToggleExpand: (path: string) => void;
  copiedKey: string | null;
  onCopyPath: (path: string) => void;
  onCopyValue: (path: string, value: unknown) => void;
  onStartExtract: (path: string, value: unknown) => void;
  onGenerateAssertion?: (path: string, value: unknown) => void;
  canExtract: boolean;
}

function JsonTreeNode({
  label,
  value,
  path,
  depth,
  expandedPaths,
  onToggleExpand,
  copiedKey,
  onCopyPath,
  onCopyValue,
  onStartExtract,
  onGenerateAssertion,
  canExtract,
}: TreeNodeProps) {
  const isArray = Array.isArray(value);
  const isObject = value !== null && typeof value === "object" && !isArray;
  const isExpandable = isArray || isObject;
  const isExpanded = expandedPaths.has(path);

  const entries: Array<[string | number, unknown]> = isArray
    ? value.map((item, idx) => [idx, item])
    : isObject
      ? Object.entries(value as Record<string, unknown>)
      : [];

  const summary = isArray
    ? `[${entries.length}]`
    : isObject
      ? `{${entries.length}}`
      : null;

  return (
    <div className="json-tree-branch" data-json-path={path}>
      <div
        className="json-tree-row"
        style={{ paddingLeft: `${depth * 16 + 6}px` }}
        data-testid="json-tree-node"
      >
        <div className="json-tree-main">
          {isExpandable ? (
            <button
              type="button"
              className="json-tree-toggle"
              aria-label={`${isExpanded ? "折叠" : "展开"} ${path}`}
              aria-expanded={isExpanded}
              onClick={() => onToggleExpand(path)}
            >
              {isExpanded ? (
                <ChevronDown size={13} strokeWidth={1.9} aria-hidden="true" />
              ) : (
                <ChevronRight size={13} strokeWidth={1.9} aria-hidden="true" />
              )}
            </button>
          ) : (
            <span className="json-tree-toggle-spacer" aria-hidden="true" />
          )}

          {label !== null && (
            <>
              <span className="json-tree-key">{label}</span>
              <span className="json-tree-colon">:</span>
            </>
          )}

          {isExpandable ? (
            <button
              type="button"
              className="json-tree-summary-btn"
              onClick={() => onToggleExpand(path)}
              title={path}
            >
              <span className="json-tree-brace">{isArray ? "[" : "{"}</span>
              {!isExpanded && <span className="json-tree-count">{entries.length} 项</span>}
              {!isExpanded && <span className="json-tree-brace">{isArray ? "]" : "}"}</span>}
              {isExpanded && <span className="json-tree-meta">{summary}</span>}
            </button>
          ) : (
            <span className={`json-tree-value ${primitiveClass(value)}`} title={path}>
              {formatPrimitivePreview(value)}
            </span>
          )}
        </div>

        <div className="json-tree-actions" role="group" aria-label={`${path} 字段快捷操作`}>
          <button
            type="button"
            className="json-tree-action-btn"
            aria-label={`复制路径 ${path}`}
            title={`复制 JSONPath (${path})`}
            onClick={() => onCopyPath(path)}
          >
            {copiedKey === `path:${path}` ? (
              <Check size={12} strokeWidth={2.2} aria-hidden="true" />
            ) : (
              <Route size={12} strokeWidth={1.85} aria-hidden="true" />
            )}
            <span>路径</span>
          </button>

          <button
            type="button"
            className="json-tree-action-btn"
            aria-label={`复制值 ${path}`}
            title="复制字段值"
            onClick={() => onCopyValue(path, value)}
          >
            {copiedKey === `val:${path}` ? (
              <Check size={12} strokeWidth={2.2} aria-hidden="true" />
            ) : (
              <Copy size={12} strokeWidth={1.85} aria-hidden="true" />
            )}
            <span>值</span>
          </button>

          {canExtract && (
            <button
              type="button"
              className="json-tree-action-btn"
              aria-label={`提取到环境变量 ${path}`}
              title="提取到当前环境变量"
              onClick={() => onStartExtract(path, value)}
            >
              <VariableIcon size={12} strokeWidth={1.85} aria-hidden="true" />
              <span>提取变量</span>
            </button>
          )}

          {onGenerateAssertion && (
            <button
              type="button"
              className="json-tree-action-btn"
              aria-label={`生成断言 ${path}`}
              title="追加 pm.test 断言到当前请求响应脚本"
              onClick={() => onGenerateAssertion(path, value)}
            >
              <FlaskConical size={12} strokeWidth={1.85} aria-hidden="true" />
              <span>生成断言</span>
            </button>
          )}
        </div>
      </div>

      {isExpandable && isExpanded && (
        <div className="json-tree-children">
          {entries.length === 0 ? (
            <div
              className="json-tree-empty-child"
              style={{ paddingLeft: `${(depth + 1) * 16 + 22}px` }}
            >
              {isArray ? "空数组" : "空对象"}
            </div>
          ) : (
            entries.map(([key, childValue]) => {
              const childPath = formatJsonPathSegment(path, key);
              return (
                <JsonTreeNode
                  key={childPath}
                  label={typeof key === "number" ? `[${key}]` : key}
                  value={childValue}
                  path={childPath}
                  depth={depth + 1}
                  expandedPaths={expandedPaths}
                  onToggleExpand={onToggleExpand}
                  copiedKey={copiedKey}
                  onCopyPath={onCopyPath}
                  onCopyValue={onCopyValue}
                  onStartExtract={onStartExtract}
                  onGenerateAssertion={onGenerateAssertion}
                  canExtract={canExtract}
                />
              );
            })
          )}
        </div>
      )}
    </div>
  );
}

function collectInitialExpanded(value: unknown, rootPath: string, maxDepth = 2): Set<string> {
  const expanded = new Set<string>();
  const walk = (node: unknown, path: string, depth: number) => {
    if (depth > maxDepth || node === null || typeof node !== "object") return;
    expanded.add(path);
    if (Array.isArray(node)) {
      node.slice(0, 25).forEach((item, idx) => {
        walk(item, formatJsonPathSegment(path, idx), depth + 1);
      });
    } else {
      Object.entries(node as Record<string, unknown>)
        .slice(0, 40)
        .forEach(([k, v]) => {
          walk(v, formatJsonPathSegment(path, k), depth + 1);
        });
    }
  };
  walk(value, rootPath, 0);
  return expanded;
}

function collectAllExpandable(value: unknown, rootPath: string): Set<string> {
  const expanded = new Set<string>();
  let visited = 0;
  const walk = (node: unknown, path: string) => {
    if (visited > 2000 || node === null || typeof node !== "object") return;
    visited += 1;
    expanded.add(path);
    if (Array.isArray(node)) {
      node.forEach((item, idx) => walk(item, formatJsonPathSegment(path, idx)));
    } else {
      Object.entries(node as Record<string, unknown>).forEach(([k, v]) =>
        walk(v, formatJsonPathSegment(path, k)),
      );
    }
  };
  walk(value, rootPath);
  return expanded;
}

export function JsonInspectorTree({
  data,
  filteredMatches = null,
  environments = [],
  activeEnvironmentId = null,
  onExtractVariable,
  onGenerateAssertion,
  onOpenEnvironments,
  onNotify,
}: JsonInspectorTreeProps) {
  const [expandedPaths, setExpandedPaths] = useState<Set<string>>(() =>
    collectInitialExpanded(data, "$", 2),
  );
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const [extractDraft, setExtractDraft] = useState<ExtractDraft | null>(null);
  const [extracting, setExtracting] = useState(false);

  useEffect(() => {
    if (filteredMatches && filteredMatches.length > 0) {
      const next = new Set<string>();
      for (const match of filteredMatches) {
        for (const p of collectInitialExpanded(match.value, match.path, 2)) {
          next.add(p);
        }
      }
      setExpandedPaths(next);
    } else {
      setExpandedPaths(collectInitialExpanded(data, "$", 2));
    }
  }, [data, filteredMatches]);

  useEffect(() => {
    if (!copiedKey) return;
    const timer = window.setTimeout(() => setCopiedKey(null), 1600);
    return () => window.clearTimeout(timer);
  }, [copiedKey]);

  const toggleExpand = (path: string) => {
    setExpandedPaths((prev) => {
      const next = new Set(prev);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });
  };

  const handleExpandAll = () => {
    if (filteredMatches && filteredMatches.length > 0) {
      const next = new Set<string>();
      for (const match of filteredMatches) {
        for (const p of collectAllExpandable(match.value, match.path)) {
          next.add(p);
        }
      }
      setExpandedPaths(next);
    } else {
      setExpandedPaths(collectAllExpandable(data, "$"));
    }
  };

  const handleCollapseAll = () => {
    setExpandedPaths(new Set());
  };

  const copyText = async (key: string, text: string, label: string) => {
    try {
      await navigator.clipboard.writeText(text);
      setCopiedKey(key);
      onNotify?.("info", `已复制${label}`);
    } catch {
      onNotify?.("error", "无法访问剪贴板，请手动复制");
    }
  };

  const handleStartExtract = (path: string, value: unknown) => {
    const suggestedName = suggestVariableNameFromPath(path);
    const lowerName = suggestedName.toLowerCase();
    const looksSensitive =
      lowerName.includes("token") ||
      lowerName.includes("secret") ||
      lowerName.includes("password") ||
      lowerName.includes("apikey") ||
      lowerName.includes("api_key");
    const defaultEnvId =
      activeEnvironmentId && environments.some((env) => env.id === activeEnvironmentId)
        ? activeEnvironmentId
        : environments[0]?.id ?? "";

    setExtractDraft({
      path,
      rawValue: serializeCopyValue(value),
      varName: suggestedName,
      secret: looksSensitive,
      targetEnvId: defaultEnvId,
    });
  };

  const handleConfirmExtract = async () => {
    if (!extractDraft || !onExtractVariable || extracting) return;
    const trimmedName = extractDraft.varName.trim();
    if (!trimmedName) {
      onNotify?.("error", "请输入变量名");
      return;
    }
    setExtracting(true);
    try {
      const ok = await onExtractVariable(trimmedName, extractDraft.rawValue, {
        secret: extractDraft.secret,
        environmentId: extractDraft.targetEnvId || null,
      });
      if (ok !== false) {
        setExtractDraft(null);
      }
    } finally {
      setExtracting(false);
    }
  };

  const envOptions: SelectOption[] = environments.map((env) => ({
    value: env.id,
    label: env.id === activeEnvironmentId ? `${env.name}（当前活动）` : env.name,
  }));

  const isFiltered = filteredMatches !== null;

  return (
    <div className="json-inspector-container" data-testid="json-inspector-tree">
      <div className="json-inspector-toolbar">
        <span className="hint">
          悬停任意节点可一键复制路径/值、提取环境变量或生成 pm.test 断言
        </span>
        <div className="button-row">
          <button
            type="button"
            className="secondary-button small"
            onClick={handleExpandAll}
          >
            全部展开
          </button>
          <button
            type="button"
            className="secondary-button small"
            onClick={handleCollapseAll}
          >
            全部折叠
          </button>
        </div>
      </div>

      {extractDraft && (
        <div className="json-extract-bar" data-testid="json-extract-form" role="region" aria-label="提取字段到环境变量">
          <div className="json-extract-head">
            <span className="json-extract-title">
              <KeyRound size={13} strokeWidth={1.85} aria-hidden="true" />
              提取 <code>{extractDraft.path}</code> 到环境变量
            </span>
            <button
              type="button"
              className="icon-ghost-button"
              aria-label="关闭提取表单"
              onClick={() => setExtractDraft(null)}
            >
              <X size={13} strokeWidth={2} aria-hidden="true" />
            </button>
          </div>

          {environments.length === 0 ? (
            <div className="json-extract-no-env">
              <span className="hint">当前工作区尚未创建任何环境，请先新建环境后再提取变量。</span>
              {onOpenEnvironments && (
                <button
                  type="button"
                  className="secondary-button small"
                  onClick={() => {
                    setExtractDraft(null);
                    onOpenEnvironments();
                  }}
                >
                  前往新建环境
                </button>
              )}
            </div>
          ) : (
            <div className="json-extract-fields">
              <input
                type="text"
                aria-label="目标变量名"
                placeholder="环境变量名，如 token"
                value={extractDraft.varName}
                onChange={(event) =>
                  setExtractDraft((cur) => (cur ? { ...cur, varName: event.target.value } : null))
                }
                onKeyDown={(event) => {
                  if (event.nativeEvent.isComposing) return;
                  if (event.key === "Enter") {
                    event.preventDefault();
                    void handleConfirmExtract();
                  } else if (event.key === "Escape") {
                    event.preventDefault();
                    event.stopPropagation();
                    setExtractDraft(null);
                  }
                }}
              />
              <SelectMenu
                ariaLabel="目标环境"
                size="sm"
                value={extractDraft.targetEnvId}
                options={envOptions}
                onChange={(nextId) =>
                  setExtractDraft((cur) => (cur ? { ...cur, targetEnvId: nextId } : null))
                }
              />
              <label className="checkbox-field">
                <input
                  type="checkbox"
                  aria-label="标记为敏感变量"
                  checked={extractDraft.secret}
                  onChange={(event) =>
                    setExtractDraft((cur) =>
                      cur ? { ...cur, secret: event.target.checked } : null,
                    )
                  }
                />
                敏感
              </label>
              <button
                type="button"
                className="primary-button small"
                disabled={extracting || !extractDraft.varName.trim() || !extractDraft.targetEnvId}
                onClick={() => void handleConfirmExtract()}
              >
                {extracting ? "写入中…" : "确认写入"}
              </button>
            </div>
          )}
        </div>
      )}

      <div className="json-tree-scroll" role="tree" aria-label="JSON 响应树形视图">
        {isFiltered ? (
          filteredMatches.length === 0 ? (
            <p className="muted json-tree-empty">JSONPath 未匹配到任何节点。</p>
          ) : (
            filteredMatches.map((match, idx) => (
              <JsonTreeNode
                key={`${match.path}-${idx}`}
                label={match.path}
                value={match.value}
                path={match.path}
                depth={0}
                expandedPaths={expandedPaths}
                onToggleExpand={toggleExpand}
                copiedKey={copiedKey}
                onCopyPath={(p) => void copyText(`path:${p}`, p, " JSONPath")}
                onCopyValue={(p, v) => void copyText(`val:${p}`, serializeCopyValue(v), "字段值")}
                onStartExtract={handleStartExtract}
                onGenerateAssertion={onGenerateAssertion}
                canExtract={Boolean(onExtractVariable)}
              />
            ))
          )
        ) : (
          <JsonTreeNode
            label="$"
            value={data}
            path="$"
            depth={0}
            expandedPaths={expandedPaths}
            onToggleExpand={toggleExpand}
            copiedKey={copiedKey}
            onCopyPath={(p) => void copyText(`path:${p}`, p, " JSONPath")}
            onCopyValue={(p, v) => void copyText(`val:${p}`, serializeCopyValue(v), "字段值")}
            onStartExtract={handleStartExtract}
            onGenerateAssertion={onGenerateAssertion}
            canExtract={Boolean(onExtractVariable)}
          />
        )}
      </div>
    </div>
  );
}
