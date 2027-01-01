import { StateEffect, StateField } from "@codemirror/state";
import { Decoration, EditorView, type DecorationSet } from "@codemirror/view";
import { useEffect, useMemo, useRef, useState } from "react";
import {
  ChevronDown,
  ChevronUp,
  Copy,
  Download,
  Filter,
  GitCompareArrows,
  Maximize2,
  Minimize2,
  Search,
  Square,
  X,
} from "lucide-react";

import type { Backend } from "../backend";
import {
  errorKindLabel,
  formatBytes,
  formatJson,
  formatJsonText,
  formatTimestamp,
  isHtmlContentType,
  isImageContentType,
  locationLabel,
  maskValue,
  normalizeError,
  parseMissingVariables,
  requestStatusLabel,
  scriptFailureKindLabel,
  stageLabel,
  statusCodeClass,
  suggestResponseFileName,
} from "../lib";
import type { ResponseSnapshot } from "../state/workbench";
import type {
  AssertionResult,
  Environment,
  KitepostError,
  ParsedSetCookie,
  RequestResultDto,
  ResponsePayload,
} from "../types";
import { evaluateJsonPath } from "../utils/jsonPath";
import {
  CodeEditor,
  languageFromContentType,
  type CodeEditorHandle,
  type CodeLanguage,
} from "./CodeEditor";
import { JsonInspectorTree } from "./JsonInspectorTree";
import { RequestTimelineView } from "./RequestTimelineView";
import { ResponseDiffView } from "./ResponseDiffView";

type ResponseTab =
  | "body"
  | "headers"
  | "cookies"
  | "assertions"
  | "diagnostics"
  | "timeline"
  | "diff";
type BodyViewMode = "formatted" | "tree" | "raw" | "preview";
type AssertionFilter = "all" | "failed";

const setResponseMatchEffect = StateEffect.define<{ from: number; to: number } | null>();

const responseMatchField = StateField.define<DecorationSet>({
  create: () => Decoration.none,
  update(value, tr) {
    let next = value.map(tr.changes);
    for (const effect of tr.effects) {
      if (effect.is(setResponseMatchEffect)) {
        if (!effect.value) {
          next = Decoration.none;
        } else {
          const docLen = tr.state.doc.length;
          const from = Math.max(0, Math.min(effect.value.from, docLen));
          const to = Math.max(from, Math.min(effect.value.to, docLen));
          next =
            to > from
              ? Decoration.set([
                  Decoration.mark({
                    tagName: "mark",
                    class: "response-match-mark",
                  }).range(from, to),
                ])
              : Decoration.none;
        }
      }
    }
    return next;
  },
  provide: (field) => EditorView.decorations.from(field),
});

const attachedMatchViews = new WeakSet<EditorView>();

export function AssertionList({ assertions }: { assertions: AssertionResult[] }) {
  if (assertions.length === 0) {
    return null;
  }
  return (
    <section className="response-section" aria-label="断言结果">
      <h3>断言结果</h3>
      <ul className="assertion-list">
        {assertions.map((assertion, index) => (
          <li
            key={index}
            className={`assertion-item ${assertion.passed ? "passed" : "failed"}`}
            data-testid="assertion-item"
          >
            <div className="assertion-head">
              <span className={`badge ${assertion.passed ? "ok" : "bad"}`}>
                {assertion.passed ? "通过" : "失败"}
              </span>
              <span className="assertion-name">{assertion.name}</span>
            </div>
            {assertion.message && <div className="assertion-message">{assertion.message}</div>}
            {assertion.diff && <div className="assertion-diff">差异：{assertion.diff}</div>}
            {(assertion.expected !== undefined || assertion.actual !== undefined) && (
              <div className="assertion-values">
                <span>期望：{formatJson(assertion.expected)}</span>
                <span>实际：{formatJson(assertion.actual)}</span>
              </div>
            )}
          </li>
        ))}
      </ul>
    </section>
  );
}

export function ScriptErrorList({ result }: { result: RequestResultDto }) {
  if (result.script_errors.length === 0) {
    return null;
  }
  return (
    <section className="response-section" aria-label="脚本错误">
      <h3>脚本错误</h3>
      <ul className="script-error-list">
        {result.script_errors.map((failure, index) => (
          <li key={index} className="script-error-item" data-testid="script-error-item">
            <div>
              <span className="badge bad">{scriptFailureKindLabel(failure.kind)}</span>
              <span className="script-path">请求路径：{failure.path || result.path}</span>
              <span className="script-stage">阶段：{stageLabel(failure.stage)}</span>
              {failure.call && <span className="script-call">调用：{failure.call}</span>}
            </div>
            <div className="script-message">原因：{failure.message}</div>
          </li>
        ))}
      </ul>
    </section>
  );
}

function ErrorBanner({ error }: { error: KitepostError }) {
  const missing = parseMissingVariables(error);
  return (
    <div className="banner error" role="alert" data-testid="error-banner">
      <strong data-testid="error-category">{errorKindLabel(error)}</strong>
      <p>{error.message}</p>
      {missing.length > 0 && (
        <ul className="missing-variable-list" data-testid="missing-variable-list">
          {missing.map((variable, index) => (
            <li key={index}>
              变量 <code>{variable.name}</code> · 位置：
              {locationLabel(variable.location)} · 字段：{variable.field}
            </li>
          ))}
        </ul>
      )}
      {error.path && <p className="hint">路径：{error.path}</p>}
      {error.stage && <p className="hint">阶段：{stageLabel(error.stage)}</p>}
      {error.call && <p className="hint">调用：{error.call}</p>}
    </div>
  );
}

function resolveAvailableBodyViews(
  response: ResponsePayload,
  effectiveRawText: string,
): {
  modes: BodyViewMode[];
  defaultMode: BodyViewMode;
  hasJson: boolean;
  parsedJson: unknown;
  isImage: boolean;
  isHtml: boolean;
} {
  const isImage = Boolean(response.image_data_url) || isImageContentType(response.content_type);
  const isHtml = isHtmlContentType(response.content_type);
  let hasJson = false;
  let parsedJson: unknown = undefined;

  if (!isImage && !isHtml) {
    if (effectiveRawText.trim()) {
      const lang = languageFromContentType(response.content_type);
      if (
        response.body_json !== undefined &&
        response.body_json !== null &&
        effectiveRawText === response.body_text
      ) {
        hasJson = true;
        parsedJson = response.body_json;
      } else if (
        lang === "json" ||
        effectiveRawText.trimStart().startsWith("{") ||
        effectiveRawText.trimStart().startsWith("[")
      ) {
        try {
          parsedJson = JSON.parse(effectiveRawText);
          hasJson = true;
        } catch {
          hasJson = false;
        }
      }
    } else if (response.body_json !== undefined && response.body_json !== null) {
      hasJson = true;
      parsedJson = response.body_json;
    }
  }

  if (isImage) {
    return {
      modes: ["preview", "raw"],
      defaultMode: "preview",
      hasJson: false,
      parsedJson: undefined,
      isImage: true,
      isHtml: false,
    };
  }
  if (isHtml) {
    return {
      modes: ["raw", "preview"],
      defaultMode: "raw",
      hasJson: false,
      parsedJson: undefined,
      isImage: false,
      isHtml: true,
    };
  }
  if (hasJson) {
    return {
      modes: ["formatted", "tree", "raw"],
      defaultMode: "formatted",
      hasJson: true,
      parsedJson,
      isImage: false,
      isHtml: false,
    };
  }
  return {
    modes: ["raw"],
    defaultMode: "raw",
    hasJson: false,
    parsedJson: undefined,
    isImage: false,
    isHtml: false,
  };
}

function ResponseBodyView({
  response,
  effectiveRawText,
  fullTextLoaded,
  loadingFullText,
  fullTextError,
  wrap,
  onToggleWrap,
  onLoadFullText,
  onSaveFile,
  canLoadFullText,
  canSaveFile,
  onActiveTextChange,
  environments,
  activeEnvironmentId,
  onExtractVariable,
  onGenerateAssertion,
  onOpenEnvironments,
  onNotify,
}: {
  response: ResponsePayload;
  effectiveRawText: string;
  fullTextLoaded: boolean;
  loadingFullText: boolean;
  fullTextError: string | null;
  wrap: boolean;
  onToggleWrap: () => void;
  onLoadFullText: () => void;
  onSaveFile: () => void;
  canLoadFullText: boolean;
  canSaveFile: boolean;
  onActiveTextChange: (text: string) => void;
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
}) {
  const viewInfo = useMemo(
    () => resolveAvailableBodyViews(response, effectiveRawText),
    [response, effectiveRawText],
  );
  const [view, setView] = useState<BodyViewMode>(viewInfo.defaultMode);
  const [query, setQuery] = useState("");
  const [index, setIndex] = useState(0);
  const [jsonPathExpr, setJsonPathExpr] = useState("");
  const searchRef = useRef<HTMLInputElement>(null);
  const editorRef = useRef<CodeEditorHandle>(null);

  useEffect(() => {
    setView(viewInfo.defaultMode);
    setIndex(0);
    setJsonPathExpr("");
  }, [response.response_id, viewInfo.defaultMode]);

  const jsonPathState = useMemo(() => {
    const trimmed = jsonPathExpr.trim();
    if (!viewInfo.hasJson || !trimmed) {
      return null;
    }
    return evaluateJsonPath(viewInfo.parsedJson, trimmed);
  }, [jsonPathExpr, viewInfo.hasJson, viewInfo.parsedJson]);

  const formatted = useMemo(() => {
    if (!viewInfo.hasJson) return effectiveRawText;
    if (jsonPathState && jsonPathState.ok) {
      const output =
        !jsonPathState.isMultiSelector && jsonPathState.values.length === 1
          ? jsonPathState.values[0]
          : jsonPathState.values;
      try {
        return JSON.stringify(output, null, 2);
      } catch {
        return effectiveRawText;
      }
    }
    try {
      return formatJsonText(effectiveRawText);
    } catch {
      return effectiveRawText;
    }
  }, [effectiveRawText, jsonPathState, viewInfo.hasJson]);

  const rawDisplayText = useMemo(() => {
    if (viewInfo.hasJson && jsonPathState && jsonPathState.ok) {
      const output =
        !jsonPathState.isMultiSelector && jsonPathState.values.length === 1
          ? jsonPathState.values[0]
          : jsonPathState.values;
      try {
        return JSON.stringify(output);
      } catch {
        return effectiveRawText;
      }
    }
    return effectiveRawText;
  }, [effectiveRawText, jsonPathState, viewInfo.hasJson]);

  const text = view === "formatted" ? formatted : rawDisplayText;
  const usesCodeEditor = view === "formatted" || view === "raw";

  useEffect(() => {
    onActiveTextChange(view === "tree" ? formatted : text);
  }, [formatted, onActiveTextChange, text, view]);

  const language = useMemo<CodeLanguage>(() => {
    if (viewInfo.hasJson) return "json";
    if (viewInfo.isHtml) return "html";
    return languageFromContentType(response.content_type);
  }, [response.content_type, viewInfo.hasJson, viewInfo.isHtml]);

  const positions = useMemo(() => {
    const offsets: number[] = [];
    if (!query || !usesCodeEditor) return offsets;
    const literal = query.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    const pattern = new RegExp(literal, "gi");
    let hit: RegExpExecArray | null;
    while ((hit = pattern.exec(text))) {
      offsets.push(hit.index);
    }
    return offsets;
  }, [query, text, usesCodeEditor]);

  const safeIndex = positions.length > 0 ? Math.min(index, positions.length - 1) : 0;
  const start = positions[safeIndex];

  // Attach data-testid="response-body" onto CodeMirror contentDOM and keep match highlight synced.
  useEffect(() => {
    if (!usesCodeEditor) return;
    const cmView = editorRef.current?.getView();
    if (!cmView) return;

    cmView.contentDOM.setAttribute("data-testid", "response-body");
    if (!attachedMatchViews.has(cmView)) {
      cmView.dispatch({
        effects: StateEffect.appendConfig.of(responseMatchField),
      });
      attachedMatchViews.add(cmView);
    }

    if (start !== undefined && query.length > 0) {
      const from = Math.min(start, cmView.state.doc.length);
      const to = Math.min(start + query.length, cmView.state.doc.length);
      cmView.dispatch({
        effects: setResponseMatchEffect.of({ from, to }),
        scrollIntoView: true,
      });
      cmView.contentDOM.querySelector("mark")?.scrollIntoView?.({ block: "nearest" });
    } else {
      cmView.dispatch({
        effects: setResponseMatchEffect.of(null),
      });
    }
  }, [query.length, start, text, usesCodeEditor]);

  useEffect(() => {
    const find = (event: KeyboardEvent) => {
      if (
        (event.ctrlKey || event.metaKey) &&
        event.key.toLowerCase() === "f" &&
        !event.altKey &&
        !event.shiftKey &&
        !event.isComposing &&
        !document.querySelector('dialog[open], [aria-modal="true"]')
      ) {
        const targetElement =
          event.target instanceof Element
            ? event.target
            : event.target instanceof Node
              ? event.target.parentElement
              : null;
        if (targetElement?.closest(".request-pane .cm-editor")) {
          return;
        }
        if (searchRef.current) {
          event.preventDefault();
          searchRef.current.focus();
          searchRef.current.select();
        }
      }
    };
    window.addEventListener("keydown", find);
    return () => window.removeEventListener("keydown", find);
  }, []);

  const step = (delta: number) => {
    if (positions.length) {
      setIndex((safeIndex + delta + positions.length) % positions.length);
    }
  };

  const showBinaryNotice = !response.body_is_utf8 && !viewInfo.isImage;
  const showTruncatedBanner = response.body_truncated && !fullTextLoaded;

  return (
    <section className="response-section response-body-section" aria-label="响应正文">
      <div className="response-body-toolbar">
        <div className="button-row">
          {viewInfo.modes.length > 1 && (
            <div className="toggle-group" role="group" aria-label="响应正文显示方式">
              {viewInfo.modes.includes("formatted") && (
                <button
                  type="button"
                  className={`toggle-button ${view === "formatted" ? "active" : ""}`}
                  aria-pressed={view === "formatted"}
                  onClick={() => {
                    setView("formatted");
                    setIndex(0);
                  }}
                >
                  格式化
                </button>
              )}
              {viewInfo.modes.includes("tree") && (
                <button
                  type="button"
                  className={`toggle-button ${view === "tree" ? "active" : ""}`}
                  aria-pressed={view === "tree"}
                  onClick={() => {
                    setView("tree");
                    setIndex(0);
                  }}
                >
                  树形
                </button>
              )}
              {viewInfo.modes.includes("raw") && (
                <button
                  type="button"
                  className={`toggle-button ${view === "raw" ? "active" : ""}`}
                  aria-pressed={view === "raw"}
                  onClick={() => {
                    setView("raw");
                    setIndex(0);
                  }}
                >
                  原文
                </button>
              )}
              {viewInfo.modes.includes("preview") && (
                <button
                  type="button"
                  className={`toggle-button ${view === "preview" ? "active" : ""}`}
                  aria-pressed={view === "preview"}
                  onClick={() => {
                    setView("preview");
                    setIndex(0);
                  }}
                >
                  预览
                </button>
              )}
            </div>
          )}

          {usesCodeEditor && (
            <button
              type="button"
              className={`secondary-button small${wrap ? " active-toggle" : ""}`}
              aria-pressed={wrap}
              onClick={onToggleWrap}
            >
              自动换行
            </button>
          )}
        </div>

        {response.content_type && (
          <span className="meta-chip" title={response.content_type}>
            {response.content_type}
          </span>
        )}
      </div>

      {viewInfo.hasJson && (
        <div className="jsonpath-filter-bar" data-testid="jsonpath-filter-bar">
          <div className="jsonpath-input-wrap">
            <Filter size={13} strokeWidth={1.85} className="jsonpath-icon" aria-hidden="true" />
            <input
              type="text"
              className="jsonpath-input"
              aria-label="JSONPath 过滤"
              placeholder="JSONPath 实时过滤，例如 $.items[*].id 或 $.data.token"
              spellCheck={false}
              value={jsonPathExpr}
              onChange={(event) => {
                setJsonPathExpr(event.target.value);
                setIndex(0);
              }}
              onKeyDown={(event) => {
                if (event.nativeEvent.isComposing) return;
                if (event.key === "Escape" && jsonPathExpr) {
                  event.preventDefault();
                  event.stopPropagation();
                  setJsonPathExpr("");
                }
              }}
            />
            {jsonPathExpr && (
              <button
                type="button"
                className="icon-ghost-button jsonpath-clear-btn"
                aria-label="清空 JSONPath"
                title="清空过滤恢复完整正文"
                onClick={() => {
                  setJsonPathExpr("");
                  setIndex(0);
                }}
              >
                <X size={13} strokeWidth={2} aria-hidden="true" />
              </button>
            )}
          </div>

          {jsonPathState && jsonPathState.ok && (
            <span
              className={`meta-chip jsonpath-match-badge ${
                jsonPathState.matches.length > 0 ? "ok" : "warn"
              }`}
              data-testid="jsonpath-match-count"
              aria-live="polite"
            >
              命中 {jsonPathState.matches.length} 项
            </span>
          )}

          {jsonPathState && !jsonPathState.ok && (
            <span
              className="jsonpath-error-hint"
              data-testid="jsonpath-error"
              role="status"
            >
              {jsonPathState.error}
            </span>
          )}
        </div>
      )}

      {showTruncatedBanner && (
        <div
          className="banner warning response-truncated-banner"
          data-testid="response-truncated-banner"
          role="status"
        >
          <div className="response-banner-text">
            <strong>大响应安全预览（总计 {formatBytes(response.body_len)}）</strong>
            <span>默认仅展示前段内容以防界面卡顿，您可以按需加载完整文本或直接保存原始文件。</span>
          </div>
          <div className="button-row">
            {canLoadFullText && (
              <button
                type="button"
                className="secondary-button small"
                disabled={loadingFullText}
                onClick={onLoadFullText}
              >
                {loadingFullText ? "正在加载…" : "查看完整文本"}
              </button>
            )}
            {canSaveFile && (
              <button type="button" className="primary-button small" onClick={onSaveFile}>
                保存为文件
              </button>
            )}
          </div>
        </div>
      )}

      {fullTextError && (
        <div className="banner error" role="alert">
          {fullTextError}
        </div>
      )}

      {showBinaryNotice && (
        <div className="banner warning" data-testid="response-binary-notice" role="status">
          <div className="response-banner-text">
            <strong>二进制响应（{formatBytes(response.body_len)}）</strong>
            <span>包含非 UTF-8 数据，文本预览可能不完整，建议保存原始字节到本地查看。</span>
          </div>
          {canSaveFile && (
            <button type="button" className="primary-button small" onClick={onSaveFile}>
              保存为文件
            </button>
          )}
        </div>
      )}

      {usesCodeEditor && (
        <div className="response-search">
          <Search size={13} strokeWidth={1.85} className="response-search-icon" aria-hidden="true" />
          <input
            ref={searchRef}
            type="search"
            aria-label="查找响应正文"
            placeholder="查找正文  Ctrl / ⌘ F"
            value={query}
            onChange={(event) => {
              setQuery(event.target.value);
              setIndex(0);
            }}
            onKeyDown={(event) => {
              if (event.nativeEvent.isComposing) return;
              if (event.key === "Enter") {
                event.preventDefault();
                step(event.shiftKey ? -1 : 1);
              }
              if (event.key === "Escape" && query) {
                event.preventDefault();
                event.stopPropagation();
                setQuery("");
                setIndex(0);
              }
            }}
          />
          {query && (
            <>
              <span aria-live="polite">
                {positions.length ? `${safeIndex + 1} / ${positions.length}` : "无匹配"}
              </span>
              <button
                type="button"
                disabled={!positions.length}
                aria-label="上一个匹配"
                onClick={() => step(-1)}
              >
                <ChevronUp size={13} strokeWidth={2} aria-hidden="true" />
              </button>
              <button
                type="button"
                disabled={!positions.length}
                aria-label="下一个匹配"
                onClick={() => step(1)}
              >
                <ChevronDown size={13} strokeWidth={2} aria-hidden="true" />
              </button>
            </>
          )}
        </div>
      )}

      {view === "preview" && viewInfo.isImage && (
        <div className="response-preview-box" data-testid="response-image-preview">
          {response.image_data_url ? (
            <>
              <img
                src={response.image_data_url}
                alt="响应图片预览"
                className="response-image-el"
              />
              <p className="hint">
                类型：{response.content_type || "image"} · 大小：{formatBytes(response.body_len)}
              </p>
            </>
          ) : (
            <p className="muted">
              图片体积较大（{formatBytes(response.body_len)}），已跳过内联预览，请点击「保存为文件」查看。
            </p>
          )}
        </div>
      )}

      {view === "preview" && viewInfo.isHtml && (
        <div className="response-preview-box" data-testid="response-html-preview">
          <p className="hint">沙箱化静态 HTML 预览：已禁止脚本执行与外部导航。</p>
          <iframe
            sandbox=""
            title="HTML 沙箱预览"
            className="response-html-iframe"
            srcDoc={effectiveRawText}
          />
        </div>
      )}

      {view === "tree" && viewInfo.hasJson && (
        <JsonInspectorTree
          data={viewInfo.parsedJson}
          filteredMatches={jsonPathState && jsonPathState.ok ? jsonPathState.matches : null}
          environments={environments}
          activeEnvironmentId={activeEnvironmentId}
          onExtractVariable={onExtractVariable}
          onGenerateAssertion={onGenerateAssertion}
          onOpenEnvironments={onOpenEnvironments}
          onNotify={onNotify}
        />
      )}

      {usesCodeEditor && (
        <CodeEditor
          ref={editorRef}
          value={text}
          language={language}
          readOnly
          lineWrap={wrap}
          fillHeight
          minHeight={200}
          ariaLabel="响应正文内容"
          dataTestId="response-body-editor"
          className="response-code-editor"
        />
      )}
    </section>
  );
}

function ResponseHeadersView({ headers }: { headers: [string, string][] }) {
  const [filter, setFilter] = useState("");
  const [copiedKey, setCopiedKey] = useState<string | null>(null);

  const term = filter.trim().toLowerCase();
  const visible = useMemo(
    () =>
      !term
        ? headers
        : headers.filter(
            ([name, value]) =>
              name.toLowerCase().includes(term) || value.toLowerCase().includes(term),
          ),
    [headers, term],
  );

  useEffect(() => {
    if (!copiedKey) return;
    const timer = window.setTimeout(() => setCopiedKey(null), 1800);
    return () => window.clearTimeout(timer);
  }, [copiedKey]);

  const copyRow = async (key: string, name: string, value: string) => {
    try {
      await navigator.clipboard.writeText(`${name}: ${value}`);
      setCopiedKey(key);
    } catch {
      setCopiedKey(null);
    }
  };

  return (
    <section className="response-section" aria-label="响应头列表">
      <div className="response-filter-row">
        <input
          type="search"
          aria-label="过滤响应头"
          placeholder="按名称或值过滤响应头…"
          value={filter}
          onChange={(event) => setFilter(event.target.value)}
          onKeyDown={(event) => {
            if (event.nativeEvent.isComposing) return;
            if (event.key === "Escape" && filter) {
              event.preventDefault();
              event.stopPropagation();
              setFilter("");
            }
          }}
        />
        <span className="hint">
          共 {visible.length} / {headers.length} 项
        </span>
      </div>
      {headers.length === 0 ? (
        <p className="muted">无响应头</p>
      ) : visible.length === 0 ? (
        <p className="muted">没有匹配的响应头</p>
      ) : (
        <table className="headers-table response-headers-table" data-testid="response-headers-table">
          <thead>
            <tr>
              <th>名称</th>
              <th>值</th>
              <th className="action-col">操作</th>
            </tr>
          </thead>
          <tbody>
            {visible.map(([name, value], index) => {
              const rowKey = `${name}-${index}`;
              return (
                <tr key={rowKey}>
                  <th>{name}</th>
                  <td>{value}</td>
                  <td className="action-col">
                    <button
                      type="button"
                      className="link-button"
                      aria-label={`复制响应头 ${name}`}
                      onClick={() => void copyRow(rowKey, name, value)}
                    >
                      {copiedKey === rowKey ? "已复制" : "复制"}
                    </button>
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      )}
    </section>
  );
}

function ResponseCookiesView({
  cookies,
  onOpenCookieManager,
}: {
  cookies: ParsedSetCookie[];
  onOpenCookieManager?: () => void;
}) {
  const [revealed, setRevealed] = useState<Set<string>>(new Set());

  const toggleReveal = (key: string) => {
    setRevealed((current) => {
      const next = new Set(current);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  };

  return (
    <section className="response-section" aria-label="响应 Cookie">
      <div className="section-head">
        <span className="hint">解析自本次响应 Set-Cookie 头（Cookie 值默认遮罩）。</span>
        {onOpenCookieManager && (
          <button type="button" className="secondary-button small" onClick={onOpenCookieManager}>
            打开 Cookie 管理器
          </button>
        )}
      </div>
      {cookies.length === 0 ? (
        <p className="muted">本次响应未返回 Set-Cookie。</p>
      ) : (
        <div className="table-scroll">
          <table className="headers-table response-cookies-table" data-testid="response-cookies-table">
            <thead>
              <tr>
                <th>名称</th>
                <th>值</th>
                <th>Domain</th>
                <th>Path</th>
                <th>过期时间</th>
                <th>属性</th>
              </tr>
            </thead>
            <tbody>
              {cookies.map((cookie, index) => {
                const rowKey = `${cookie.name}-${cookie.domain ?? ""}-${cookie.path ?? ""}-${index}`;
                const isRevealed = revealed.has(rowKey);
                const expiresLabel = cookie.expires
                  ? cookie.expires
                  : cookie.expires_at_ms
                    ? formatTimestamp(cookie.expires_at_ms)
                    : cookie.max_age !== undefined && cookie.max_age !== null
                      ? `Max-Age=${cookie.max_age}s`
                      : "会话";
                const flags = [
                  cookie.http_only ? "HttpOnly" : "",
                  cookie.secure ? "Secure" : "",
                  cookie.same_site ? `SameSite=${cookie.same_site}` : "",
                ].filter(Boolean);

                return (
                  <tr key={rowKey} data-testid="response-cookie-row">
                    <th>{cookie.name}</th>
                    <td>
                      <div className="cookie-value-cell">
                        <code>{isRevealed ? cookie.value : maskValue(cookie.value)}</code>
                        <button
                          type="button"
                          className="link-button"
                          aria-label={`${isRevealed ? "隐藏" : "显示"} Cookie ${cookie.name} 值`}
                          onClick={() => toggleReveal(rowKey)}
                        >
                          {isRevealed ? "隐藏" : "显示"}
                        </button>
                      </div>
                    </td>
                    <td>{cookie.domain || "—"}</td>
                    <td>{cookie.path || "/"}</td>
                    <td>{expiresLabel}</td>
                    <td>{flags.length > 0 ? flags.join(" · ") : "—"}</td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}
    </section>
  );
}

export interface ResponseState {
  loading: boolean;
  result: RequestResultDto | null;
  error: KitepostError | null;
  locallyCancelled: boolean;
}

interface ResponsePanelProps {
  state: ResponseState;
  responseHistory?: ResponseSnapshot[];
  onCancel: () => void;
  backend?: Backend;
  responseWrap?: boolean;
  onToggleWrap?: (wrap: boolean) => void;
  onOpenCookieManager?: () => void;
  environments?: Environment[];
  activeEnvironmentId?: string | null;
  onExtractVariable?: (
    varName: string,
    value: string,
    options: { secret: boolean; environmentId?: string | null },
  ) => Promise<boolean> | boolean | void;
  onGenerateAssertion?: (jsonPath: string, value: unknown) => void;
  onOpenEnvironments?: () => void;
}

export function ResponsePanel({
  state,
  responseHistory = [],
  onCancel,
  backend,
  responseWrap,
  onToggleWrap,
  onOpenCookieManager,
  environments = [],
  activeEnvironmentId = null,
  onExtractVariable,
  onGenerateAssertion,
  onOpenEnvironments,
}: ResponsePanelProps) {
  const { loading, result, error, locallyCancelled } = state;

  const [activeTab, setActiveTab] = useState<ResponseTab>("body");
  const [assertionFilter, setAssertionFilter] = useState<AssertionFilter>("all");
  const [expanded, setExpanded] = useState(false);
  const [localWrap, setLocalWrap] = useState(responseWrap ?? true);
  const [actionMessage, setActionMessage] = useState<{ kind: "info" | "success" | "error"; text: string } | null>(null);
  const [fullTextState, setFullTextState] = useState<{ responseId: string; text: string } | null>(null);
  const [loadingFullText, setLoadingFullText] = useState(false);
  const [fullTextError, setFullTextError] = useState<string | null>(null);
  const [savingFile, setSavingFile] = useState(false);
  const activeTextRef = useRef("");

  const effectiveWrap = responseWrap ?? localWrap;

  useEffect(() => {
    if (responseWrap !== undefined) {
      setLocalWrap(responseWrap);
    }
  }, [responseWrap]);

  // Auto-select the most useful tab when a new result arrives.
  useEffect(() => {
    if (!result) return;
    setAssertionFilter("all");
    setFullTextError(null);
    if (!result.response && (result.error || result.script_errors.length > 0)) {
      setActiveTab("diagnostics");
    } else if (activeTab !== "diff") {
      setActiveTab("body");
    }
  }, [result]);

  useEffect(() => {
    if (!actionMessage) return;
    const timer = window.setTimeout(() => setActionMessage(null), 2600);
    return () => window.clearTimeout(timer);
  }, [actionMessage]);

  useEffect(() => {
    if (!expanded) return;
    const handleEsc = (event: KeyboardEvent) => {
      if (
        event.key !== "Escape" ||
        event.defaultPrevented ||
        event.isComposing ||
        document.querySelector(
          'dialog[open], [aria-modal="true"], [role="menu"], [role="listbox"]',
        )
      ) {
        return;
      }
      event.preventDefault();
      setExpanded(false);
    };
    window.addEventListener("keydown", handleEsc);
    return () => window.removeEventListener("keydown", handleEsc);
  }, [expanded]);

  const response = result?.response ?? null;
  const fullTextLoaded = Boolean(response && fullTextState?.responseId === response.response_id);
  const effectiveRawText = response
    ? fullTextLoaded && fullTextState
      ? fullTextState.text
      : response.body_text
    : "";

  const handleToggleWrap = () => {
    const next = !effectiveWrap;
    setLocalWrap(next);
    onToggleWrap?.(next);
  };

  const handleCopyBody = async () => {
    if (!response) return;
    const content = activeTextRef.current || effectiveRawText;
    try {
      await navigator.clipboard.writeText(content);
      setActionMessage({ kind: "info", text: "已复制" });
    } catch {
      setActionMessage({ kind: "error", text: "无法访问剪贴板，请手动复制" });
    }
  };

  const handleLoadFullText = async () => {
    if (!backend || !response || loadingFullText) return;
    setLoadingFullText(true);
    setFullTextError(null);
    try {
      const fullText = await backend.getResponseFullText(response.response_id);
      setFullTextState({ responseId: response.response_id, text: fullText });
    } catch (err) {
      setFullTextError(normalizeError(err).message);
    } finally {
      setLoadingFullText(false);
    }
  };

  const handleSaveFile = async () => {
    if (!backend || !response || savingFile) return;
    setSavingFile(true);
    try {
      const targetPath = await backend.pickSaveFile({
        title: "保存响应为文件",
        default_file_name: suggestResponseFileName(response.url, response.content_type),
      });
      if (!targetPath) return;
      const savedPath = await backend.saveResponseBody(response.response_id, targetPath);
      setActionMessage({ kind: "info", text: `已保存到 ${savedPath}` });
    } catch (err) {
      setActionMessage({ kind: "error", text: normalizeError(err).message });
    } finally {
      setSavingFile(false);
    }
  };

  const assertionsTotal = result?.assertions.length ?? 0;
  const assertionsPassed = result?.assertions.filter((a) => a.passed).length ?? 0;
  const assertionsFailed = assertionsTotal - assertionsPassed;
  const diagnosticsCount =
    (result?.script_errors.length ?? 0) + (result?.error ? 1 : 0);
  const hopCount = result?.timeline?.hops?.length ?? 0;

  const filteredAssertions = useMemo(() => {
    if (!result) return [];
    if (assertionFilter === "failed") {
      return result.assertions.filter((item) => !item.passed);
    }
    return result.assertions;
  }, [assertionFilter, result]);

  const computedHeadersLen = useMemo(() => {
    if (!response) return 0;
    if (typeof response.headers_len === "number" && response.headers_len >= 0) {
      return response.headers_len;
    }
    return response.headers.reduce((sum, [k, v]) => sum + k.length + v.length + 4, 0);
  }, [response]);

  return (
    <section
      className={`response-panel${expanded ? " expanded" : ""}`}
      aria-label="响应查看"
      data-testid="response-panel"
    >
      <div className="section-head response-panel-head">
        <h2>响应</h2>
        <div className="button-row">
          {loading && (
            <button type="button" className="danger-button small" onClick={onCancel}>
              <Square size={12} strokeWidth={2} aria-hidden="true" />
              取消当前请求
            </button>
          )}
          {!loading && !locallyCancelled && response && (
            <>
              <button
                type="button"
                className="secondary-button small"
                onClick={() => void handleCopyBody()}
              >
                <Copy size={12} strokeWidth={1.85} aria-hidden="true" />
                复制正文
              </button>
              {backend && (
                <button
                  type="button"
                  className="secondary-button small"
                  disabled={savingFile}
                  onClick={() => void handleSaveFile()}
                >
                  <Download size={12} strokeWidth={1.85} aria-hidden="true" />
                  {savingFile ? "正在保存…" : "保存为文件"}
                </button>
              )}
              <button
                type="button"
                className="secondary-button small"
                aria-pressed={expanded}
                onClick={() => setExpanded((v) => !v)}
              >
                {expanded ? (
                  <Minimize2 size={12} strokeWidth={1.85} aria-hidden="true" />
                ) : (
                  <Maximize2 size={12} strokeWidth={1.85} aria-hidden="true" />
                )}
                {expanded ? "退出全屏" : "全屏查看"}
              </button>
            </>
          )}
        </div>
      </div>

      {actionMessage && (
        <div
          className={`hint response-action-feedback ${
            actionMessage.kind === "error" ? "error-text" : ""
          }`}
          role={actionMessage.kind === "error" ? "alert" : "status"}
        >
          {actionMessage.text}
        </div>
      )}

      {loading && (
        <div className="loading-state" role="status" data-testid="response-loading">
          <span className="spinner" aria-hidden="true" />
          正在发送请求…
        </div>
      )}

      {!loading && locallyCancelled && (
        <div className="cancelled-state" role="status" data-testid="cancelled-state">
          <strong>请求已取消</strong>
          <p>已停止等待响应，可继续编辑并重新发送。</p>
        </div>
      )}

      {!loading && !locallyCancelled && error && <ErrorBanner error={error} />}

      {!loading && !locallyCancelled && !error && !result && (
        <p className="muted" data-testid="response-idle">
          尚未发送请求。填写请求后点击“发送”。
        </p>
      )}

      {!loading && !locallyCancelled && result && (
        <div className="response-content">
          {/* Fixed top status summary bar */}
          <div className="response-summary-bar" data-testid="response-summary-bar">
            <div className="response-meta">
              <span
                className={`badge ${result.status === "passed" ? "ok" : "bad"}`}
                data-testid="result-status"
              >
                {requestStatusLabel(result.status)}
              </span>
              {response && (
                <>
                  <span
                    className={`status-pill ${statusCodeClass(response.status)}`}
                    data-testid="response-status"
                  >
                    {response.status} {response.status_text}
                  </span>
                  <span className="meta-chip" data-testid="response-duration">
                    耗时 {response.duration_ms} ms
                  </span>
                  <span
                    className="meta-chip"
                    data-testid="response-size"
                    title={`响应体 ${response.body_len} 字节 · 响应头 ${computedHeadersLen} 字节 · 总计 ${response.body_len + computedHeadersLen} 字节`}
                  >
                    大小 {formatBytes(response.body_len)}
                  </span>
                  <span
                    className="meta-chip response-size-breakdown"
                    data-testid="response-size-breakdown"
                    title={`响应头 ${computedHeadersLen} B / 响应体 ${response.body_len} B`}
                  >
                    头 {formatBytes(computedHeadersLen)} / 体 {formatBytes(response.body_len)}
                  </span>
                </>
              )}
              {result.sent_request?.tls_verification_skipped && (
                <span className="badge warn" data-testid="tls-skipped-warning">
                  已跳过 TLS 校验
                </span>
              )}
              {result.path && <span className="meta-chip">{result.path}</span>}
              {result.request_sent && !response && <span className="meta-chip">已发送</span>}
              {!result.request_sent && (
                <span className="meta-chip" data-testid="request-not-sent">
                  请求未发送
                </span>
              )}
            </div>
            {response && <p className="hint response-url">请求地址：{response.url}</p>}
          </div>

          {/* Subtle error alert strip when user is on another tab */}
          {activeTab !== "diagnostics" && diagnosticsCount > 0 && (
            <div className="response-inline-alert" role="status">
              <span>本次执行存在 {diagnosticsCount} 项错误或脚本异常</span>
              <button
                type="button"
                className="link-button"
                onClick={() => setActiveTab("diagnostics")}
              >
                查看脚本与错误
              </button>
            </div>
          )}

          {/* 7-Tab Navigation */}
          <div className="subtabs response-tabs" role="tablist" aria-label="响应视图">
            <button
              type="button"
              role="tab"
              aria-selected={activeTab === "body"}
              className={`subtab${activeTab === "body" ? " active" : ""}`}
              onClick={() => setActiveTab("body")}
            >
              正文
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={activeTab === "headers"}
              className={`subtab${activeTab === "headers" ? " active" : ""}`}
              onClick={() => setActiveTab("headers")}
            >
              响应头
              {response && response.headers.length > 0 && (
                <span className="tab-count">{response.headers.length}</span>
              )}
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={activeTab === "cookies"}
              className={`subtab${activeTab === "cookies" ? " active" : ""}`}
              onClick={() => setActiveTab("cookies")}
            >
              Cookie
              {response && response.cookies.length > 0 && (
                <span className="tab-count">{response.cookies.length}</span>
              )}
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={activeTab === "assertions"}
              className={`subtab${activeTab === "assertions" ? " active" : ""}`}
              onClick={() => setActiveTab("assertions")}
            >
              断言
              {assertionsTotal > 0 && (
                <span className={`tab-count ${assertionsFailed > 0 ? "danger" : "ok"}`}>
                  {assertionsPassed}/{assertionsTotal}
                </span>
              )}
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={activeTab === "diagnostics"}
              className={`subtab${activeTab === "diagnostics" ? " active" : ""}`}
              onClick={() => setActiveTab("diagnostics")}
            >
              脚本与错误
              {diagnosticsCount > 0 && <span className="tab-count danger">{diagnosticsCount}</span>}
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={activeTab === "timeline"}
              aria-label="时间线（请求详情）"
              className={`subtab${activeTab === "timeline" ? " active" : ""}`}
              onClick={() => setActiveTab("timeline")}
            >
              时间线
              {hopCount > 1 && <span className="tab-count">{hopCount} 跳</span>}
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={activeTab === "diff"}
              className={`subtab${activeTab === "diff" ? " active" : ""}`}
              onClick={() => setActiveTab("diff")}
            >
              <GitCompareArrows size={12} strokeWidth={1.85} aria-hidden="true" />
              对比
              {responseHistory.length >= 2 && (
                <span className="tab-count">{responseHistory.length}</span>
              )}
            </button>
          </div>

          <div className="response-tab-body" role="tabpanel">
            {activeTab === "body" &&
              (response ? (
                <ResponseBodyView
                  response={response}
                  effectiveRawText={effectiveRawText}
                  fullTextLoaded={fullTextLoaded}
                  loadingFullText={loadingFullText}
                  fullTextError={fullTextError}
                  wrap={effectiveWrap}
                  onToggleWrap={handleToggleWrap}
                  onLoadFullText={() => void handleLoadFullText()}
                  onSaveFile={() => void handleSaveFile()}
                  canLoadFullText={Boolean(backend)}
                  canSaveFile={Boolean(backend)}
                  onActiveTextChange={(nextText) => {
                    activeTextRef.current = nextText;
                  }}
                  environments={environments}
                  activeEnvironmentId={activeEnvironmentId}
                  onExtractVariable={onExtractVariable}
                  onGenerateAssertion={onGenerateAssertion}
                  onOpenEnvironments={onOpenEnvironments}
                  onNotify={(kind, text) => setActionMessage({ kind, text })}
                />
              ) : (
                <p className="muted">本次请求未返回响应正文。</p>
              ))}

            {activeTab === "headers" &&
              (response ? (
                <ResponseHeadersView headers={response.headers} />
              ) : (
                <p className="muted">本次请求未返回响应头。</p>
              ))}

            {activeTab === "cookies" && (
              <ResponseCookiesView
                cookies={response?.cookies ?? []}
                onOpenCookieManager={onOpenCookieManager}
              />
            )}

            {activeTab === "assertions" && (
              <section className="response-section" aria-label="断言视图">
                {assertionsTotal > 0 && (
                  <div className="toggle-group" role="group" aria-label="按断言状态筛选">
                    <button
                      type="button"
                      className={`toggle-button ${assertionFilter === "all" ? "active" : ""}`}
                      aria-pressed={assertionFilter === "all"}
                      onClick={() => setAssertionFilter("all")}
                    >
                      全部（{assertionsTotal}）
                    </button>
                    <button
                      type="button"
                      className={`toggle-button ${assertionFilter === "failed" ? "active" : ""}`}
                      aria-pressed={assertionFilter === "failed"}
                      onClick={() => setAssertionFilter("failed")}
                    >
                      仅失败（{assertionsFailed}）
                    </button>
                  </div>
                )}
                {assertionsTotal === 0 ? (
                  <p className="muted">当前请求没有断言结果。</p>
                ) : filteredAssertions.length === 0 ? (
                  <p className="muted">全部断言均已通过。</p>
                ) : (
                  <AssertionList assertions={filteredAssertions} />
                )}
              </section>
            )}

            {activeTab === "diagnostics" && (
              <section className="response-section" aria-label="脚本与错误">
                {result.error && <ErrorBanner error={result.error} />}
                {!response && result.script_errors.length > 0 && !result.request_sent && (
                  <p className="hint">前置脚本失败，请求未发送。</p>
                )}
                <ScriptErrorList result={result} />
                {diagnosticsCount === 0 && (
                  <p className="muted">无脚本错误或传输异常。</p>
                )}
              </section>
            )}

            {activeTab === "timeline" && <RequestTimelineView result={result} />}

            {activeTab === "diff" && <ResponseDiffView snapshots={responseHistory} />}
          </div>
        </div>
      )}
    </section>
  );
}
