import { useEffect, useMemo, useRef, useState } from "react";

import { formatJsonText, normalizeError } from "../lib";
import {
  HTTP_METHODS,
  type Auth,
  type Collection,
  type CurlWarning,
  type FormPart,
  type HttpOptions,
  type Param,
  type ProxyConfig,
  type ProxyMode,
  type Request,
  type RequestBody,
  type Settings,
} from "../types";
import {
  formatUrlWithQuery,
  isCurlCommand,
  mergeLegacyUrlQuery,
  stripRawQueryFromUrl,
  syncUrlToQuery,
} from "../urlQuery";
import type { ResolvedVariable } from "../variables";
import { AuthEditor } from "./AuthEditor";
import { CodeEditor, languageFromContentType, type CodeEditorHandle } from "./CodeEditor";
import { ParamListEditor } from "./KeyValueEditor";
import { ScriptsEditor } from "./ScriptsEditor";
import { VariableInput } from "./VariableInput";

type EditorTab = "params" | "headers" | "body" | "auth" | "scripts" | "settings";

export type DraftKind = "collection" | "history" | "curl" | "new";

interface RawFormatPreset {
  id: "json" | "xml" | "html" | "text";
  label: string;
  contentType: string;
}

const RAW_FORMAT_PRESETS: readonly RawFormatPreset[] = [
  { id: "json", label: "JSON", contentType: "application/json" },
  { id: "xml", label: "XML", contentType: "application/xml" },
  { id: "html", label: "HTML", contentType: "text/html" },
  { id: "text", label: "纯文本", contentType: "text/plain" },
];

interface RequestEditorProps {
  draft: Request;
  collectionId: string | null;
  draftKind: DraftKind;
  dirty: boolean;
  collections: Collection[];
  effectiveAuthValue: Auth;
  inheritLabel: string;
  workspaceSettings?: Settings;
  variableScope?: Map<string, ResolvedVariable>;
  onAddMissingVariable?: (name: string, target: "environment" | "collection") => void;
  canAddToEnvironment?: boolean;
  loading: boolean;
  saving: boolean;
  shortcutsEnabled: boolean;
  curlWarnings: CurlWarning[];
  curlBlocked: boolean;
  onChange: (draft: Request) => void;
  onPickFile: (index: number) => void;
  onPickBinaryFile?: () => void;
  onImportCurlPaste?: (command: string) => Promise<void>;
  onSend: () => void;
  onCancel: () => void;
  onSave: () => void;
  onSaveAs: (collectionId: string) => void;
  onAckCurlWarnings: () => void;
  onExportCurl: () => void;
}

function changeBodyType(type: RequestBody["type"]): RequestBody {
  switch (type) {
    case "none":
      return { type: "none" };
    case "raw":
      return { type: "raw", content_type: "application/json", text: "" };
    case "url_encoded":
      return { type: "url_encoded", params: [] };
    case "multipart":
      return { type: "multipart", parts: [] };
    case "binary":
      return { type: "binary", path: "", content_type: null };
  }
}

function describeJsonError(text: string, err: unknown): string {
  const message = err instanceof Error ? err.message : String(err);
  const posMatch = /position\s+(\d+)/i.exec(message);
  if (posMatch) {
    const offset = Math.min(Number.parseInt(posMatch[1], 10), text.length);
    const before = text.slice(0, offset);
    const lines = before.split("\n");
    const line = lines.length;
    const col = (lines[lines.length - 1]?.length ?? 0) + 1;
    return `第 ${line} 行第 ${col} 列存在 JSON 语法错误，已保留原文。未加引号的变量可在发送时解析。`;
  }
  const lineColMatch = /line\s+(\d+)\s+column\s+(\d+)/i.exec(message);
  if (lineColMatch) {
    return `第 ${lineColMatch[1]} 行第 ${lineColMatch[2]} 列存在 JSON 语法错误，已保留原文。未加引号的变量可在发送时解析。`;
  }
  return "当前文本不是有效的 JSON，已保留原文。未加引号的变量可在发送时解析。";
}

function normalizeHttpOptions(options: HttpOptions | null | undefined): HttpOptions | null {
  if (!options) return null;
  const cleaned: HttpOptions = {};
  if (options.follow_redirects !== undefined && options.follow_redirects !== null) {
    cleaned.follow_redirects = options.follow_redirects;
  }
  if (options.max_redirects !== undefined && options.max_redirects !== null) {
    cleaned.max_redirects = options.max_redirects;
  }
  if (options.verify_tls !== undefined && options.verify_tls !== null) {
    cleaned.verify_tls = options.verify_tls;
  }
  if (options.proxy) {
    cleaned.proxy = options.proxy;
  }
  if (options.auto_send_cookies !== undefined && options.auto_send_cookies !== null) {
    cleaned.auto_send_cookies = options.auto_send_cookies;
  }
  if (options.auto_store_cookies !== undefined && options.auto_store_cookies !== null) {
    cleaned.auto_store_cookies = options.auto_store_cookies;
  }
  return Object.keys(cleaned).length > 0 ? cleaned : null;
}

function hasHttpOptionOverrides(options: HttpOptions | null | undefined): boolean {
  return normalizeHttpOptions(options) !== null;
}

function triStateToString(value: boolean | null | undefined): "inherit" | "true" | "false" {
  if (value === true) return "true";
  if (value === false) return "false";
  return "inherit";
}

function stringToTriState(value: string): boolean | null {
  if (value === "true") return true;
  if (value === "false") return false;
  return null;
}

function MultipartEditor({
  parts,
  variableScope,
  onAddMissingVariable,
  canAddToEnvironment,
  canAddToCollection,
  onChange,
  onPickFile,
}: {
  parts: FormPart[];
  variableScope?: Map<string, ResolvedVariable>;
  onAddMissingVariable?: (name: string, target: "environment" | "collection") => void;
  canAddToEnvironment?: boolean;
  canAddToCollection?: boolean;
  onChange: (parts: FormPart[]) => void;
  onPickFile: (index: number) => void;
}) {
  const update = (index: number, patch: Partial<FormPart>) => {
    onChange(parts.map((part, i) => (i === index ? ({ ...part, ...patch } as FormPart) : part)));
  };
  return (
    <div className="kv-editor">
      {parts.length === 0 && <p className="muted">暂无表单部分</p>}
      {parts.map((part, index) => (
        <div className="multipart-row" key={index}>
          <input
            type="checkbox"
            aria-label={`启用表单部分 ${index + 1}`}
            checked={part.enabled}
            onChange={(event) => update(index, { enabled: event.target.checked })}
          />
          <select
            aria-label={`表单部分类型 ${index + 1}`}
            value={part.type}
            onChange={(event) =>
              update(
                index,
                event.target.value === "file"
                  ? { type: "file", key: part.key, path: "", enabled: part.enabled }
                  : { type: "field", key: part.key, value: "", enabled: part.enabled },
              )
            }
          >
            <option value="field">文本字段</option>
            <option value="file">文件</option>
          </select>
          <input
            aria-label={`表单部分名称 ${index + 1}`}
            value={part.key}
            placeholder="字段名"
            onChange={(event) => update(index, { key: event.target.value })}
          />
          {part.type === "field" ? (
            <VariableInput
              aria-label={`表单部分值 ${index + 1}`}
              value={part.value}
              placeholder="字段值"
              variableScope={variableScope}
              onAddMissingVariable={onAddMissingVariable}
              canAddToEnvironment={canAddToEnvironment}
              canAddToCollection={canAddToCollection}
              onChange={(value) => update(index, { value } as Partial<FormPart>)}
            />
          ) : (
            <>
              <input
                aria-label={`表单文件路径 ${index + 1}`}
                value={part.path}
                placeholder="本地文件路径"
                onChange={(event) => update(index, { path: event.target.value } as Partial<FormPart>)}
              />
              <button
                type="button"
                className="secondary-button small"
                aria-label={`选择文件 ${index + 1}`}
                onClick={() => onPickFile(index)}
              >
                选择文件
              </button>
              <input
                aria-label={`表单文件类型 ${index + 1}`}
                value={part.content_type ?? ""}
                placeholder="Content-Type（可选）"
                onChange={(event) =>
                  update(index, { content_type: event.target.value || null } as Partial<FormPart>)
                }
              />
            </>
          )}
          <button
            type="button"
            className="link-button danger"
            aria-label={`删除表单部分 ${index + 1}`}
            onClick={() => onChange(parts.filter((_, i) => i !== index))}
          >
            删除
          </button>
        </div>
      ))}
      <div className="button-row">
        <button
          type="button"
          className="secondary-button"
          onClick={() =>
            onChange([...parts, { type: "field", key: "", value: "", enabled: true }])
          }
        >
          添加表单字段
        </button>
        <button
          type="button"
          className="secondary-button"
          onClick={() =>
            onChange([
              ...parts,
              { type: "file", key: "", path: "", enabled: true, content_type: null },
            ])
          }
        >
          添加文件
        </button>
      </div>
    </div>
  );
}

export function RequestEditor({
  draft,
  collectionId,
  draftKind,
  dirty,
  collections,
  effectiveAuthValue,
  inheritLabel,
  workspaceSettings,
  variableScope,
  onAddMissingVariable,
  canAddToEnvironment = true,
  loading,
  saving,
  shortcutsEnabled,
  curlWarnings,
  curlBlocked,
  onChange,
  onPickFile,
  onPickBinaryFile,
  onImportCurlPaste,
  onSend,
  onCancel,
  onSave,
  onSaveAs,
  onAckCurlWarnings,
  onExportCurl,
}: RequestEditorProps) {
  const [tab, setTab] = useState<EditorTab>("params");
  const [saveTarget, setSaveTarget] = useState<string>("");
  const [jsonError, setJsonError] = useState<string | null>(null);
  const [pendingCurlPaste, setPendingCurlPaste] = useState<string | null>(null);
  const [pastingCurl, setPastingCurl] = useState(false);
  const [pasteCurlError, setPasteCurlError] = useState<string | null>(null);
  const [showProxyPassword, setShowProxyPassword] = useState(false);
  const bodyEditorRef = useRef<CodeEditorHandle | null>(null);

  // Bidirectional URL <-> Query state derived synchronously at render time.
  // Keep `localUrlEdit` only while `(draft.url, draft.query)` matches our own
  // latest keystroke so typing trailing `?` or `&` never jumps the cursor, while
  // external updates (cURL paste, param table edits, tab updates) reflect on the
  // very first render frame with zero useEffect lag.
  const displayedQuery = useMemo(
    () => mergeLegacyUrlQuery(draft.url, draft.query),
    [draft.url, draft.query],
  );
  const derivedDisplayUrl = useMemo(() => {
    const cleanBase = stripRawQueryFromUrl(draft.url);
    return displayedQuery.length > 0
      ? formatUrlWithQuery(cleanBase, displayedQuery)
      : draft.url;
  }, [draft.url, displayedQuery]);

  const [localUrlEdit, setLocalUrlEdit] = useState<{
    url: string;
    query: Param[];
    raw: string;
  } | null>(null);

  const urlText =
    localUrlEdit &&
    localUrlEdit.url === draft.url &&
    localUrlEdit.query === draft.query
      ? localUrlEdit.raw
      : derivedDisplayUrl;

  const patch = (changes: Partial<Request>) => onChange({ ...draft, ...changes });

  const handleUrlChange = (nextRawUrl: string) => {
    const synced = syncUrlToQuery(nextRawUrl, displayedQuery);
    setLocalUrlEdit({ url: synced.url, query: synced.query, raw: nextRawUrl });
    patch({ url: synced.url, query: synced.query });
  };

  const updateQuery = (query: Param[]) => {
    setLocalUrlEdit(null);
    const cleanUrl = stripRawQueryFromUrl(draft.url);
    if (cleanUrl !== draft.url) {
      patch({ url: cleanUrl, query });
    } else {
      patch({ query });
    }
  };

  const updateHeaders = (headers: Param[]) => patch({ headers });

  const setBody = (body: RequestBody) => patch({ body });

  const updateBody = (next: RequestBody) => {
    setJsonError(null);
    setBody(next);
  };

  const formatBody = () => {
    if (draft.body.type !== "raw") return;
    try {
      updateBody({ ...draft.body, text: formatJsonText(draft.body.text) });
    } catch (err) {
      setJsonError(describeJsonError(draft.body.text, err));
    }
  };

  const updateHttpOptions = (changes: Partial<HttpOptions>) => {
    const current = draft.http_options ?? {};
    const next = normalizeHttpOptions({ ...current, ...changes });
    patch({ http_options: next });
  };

  const updateProxy = (nextProxy: ProxyConfig | null) => {
    updateHttpOptions({ proxy: nextProxy });
  };

  const confirmPasteCurl = async () => {
    if (!pendingCurlPaste || !onImportCurlPaste || pastingCurl) return;
    setPastingCurl(true);
    setPasteCurlError(null);
    try {
      await onImportCurlPaste(pendingCurlPaste);
      setPendingCurlPaste(null);
    } catch (err) {
      setPasteCurlError(normalizeError(err).message);
    } finally {
      setPastingCurl(false);
    }
  };

  const targetCollection = collections.some((c) => c.id === saveTarget)
    ? saveTarget
    : collections[0]?.id ?? "";

  useEffect(() => {
    const handleShortcut = (event: KeyboardEvent) => {
      if (
        !shortcutsEnabled ||
        event.defaultPrevented ||
        event.isComposing ||
        event.altKey ||
        event.shiftKey ||
        !(event.ctrlKey || event.metaKey)
      ) {
        return;
      }
      if (event.target instanceof Element && event.target.closest(".sidebar, .run-panel")) return;
      if (event.key === "Enter") {
        event.preventDefault();
        if (!event.repeat && !loading && !curlBlocked) onSend();
      } else if (event.key.toLowerCase() === "s") {
        event.preventDefault();
        if (event.repeat || saving || curlBlocked) return;
        if (collectionId) onSave();
        else if (targetCollection) onSaveAs(targetCollection);
      }
    };
    window.addEventListener("keydown", handleShortcut);
    return () => window.removeEventListener("keydown", handleShortcut);
  }, [
    collectionId,
    curlBlocked,
    loading,
    onSave,
    onSaveAs,
    onSend,
    saving,
    shortcutsEnabled,
    targetCollection,
  ]);

  // Tab indicator counts / dots
  const enabledQueryCount = displayedQuery.filter((p) => p.enabled && p.key.trim() !== "").length;
  const enabledHeaderCount = draft.headers.filter((h) => h.enabled && h.key.trim() !== "").length;
  const hasBodyConfig = draft.body.type !== "none";
  const hasAuthConfig = draft.auth.type !== "inherit" && draft.auth.type !== "none";
  const scriptCount = draft.scripts.events.length;
  const hasSettingsOverride =
    draft.timeout_ms !== undefined && draft.timeout_ms !== null
      ? true
      : hasHttpOptionOverrides(draft.http_options);

  const effectiveVerifyTls =
    draft.http_options?.verify_tls ?? workspaceSettings?.verify_tls ?? true;
  const tlsSkipped = effectiveVerifyTls === false;
  const rawLang =
    draft.body.type === "raw" ? languageFromContentType(draft.body.content_type) : "text";
  const activeRawPresetId: RawFormatPreset["id"] =
    rawLang === "json" || rawLang === "xml" || rawLang === "html" ? rawLang : "text";

  const canAddToCollection = Boolean(collectionId);
  const proxyModeValue: "inherit" | ProxyMode = draft.http_options?.proxy?.mode ?? "inherit";
  const customProxy =
    draft.http_options?.proxy?.mode === "custom" ? draft.http_options.proxy : null;

  return (
    <section className="request-editor" aria-label="请求编辑">
      {draftKind === "history" && (
        <div className="banner info" role="status">
          历史草稿：修改只作用于当前草稿，不会改写原集合中的请求。
        </div>
      )}
      {draftKind === "curl" && (
        <div className="banner info" role="status">
          cURL 导入草稿：可编辑后保存到集合。
        </div>
      )}

      {curlWarnings.length > 0 && (
        <div
          className={`banner ${curlBlocked ? "warning" : "warn-ack"}`}
          role="alert"
          data-testid="curl-warnings"
        >
          <strong>cURL 导入警告（无法等价表示的选项）</strong>
          <ul>
            {curlWarnings.map((warning, index) => (
              <li key={index}>
                <code>{warning.option}</code>：{warning.reason}
              </li>
            ))}
          </ul>
          {curlBlocked ? (
            <div className="banner-actions">
              <span>存在未处理的 cURL 警告，已阻止发送。</span>
              <button type="button" className="secondary-button" onClick={onAckCurlWarnings}>
                确认警告并解除阻止
              </button>
            </div>
          ) : (
            <span className="hint">已确认警告，可编辑请求后发送。</span>
          )}
        </div>
      )}

      <div className="request-actions">
        <input
          className="name-input"
          aria-label="请求名称"
          value={draft.name}
          placeholder="请求名称"
          onChange={(event) => patch({ name: event.target.value })}
        />
        {collectionId ? (
          <button
            type="button"
            className="secondary-button"
            disabled={saving}
            title="Ctrl / ⌘ + S"
            onClick={onSave}
          >
            保存请求
          </button>
        ) : (
          <div className="save-as-row">
            <select
              aria-label="保存到集合"
              value={targetCollection}
              onChange={(event) => setSaveTarget(event.target.value)}
              disabled={collections.length === 0}
            >
              {collections.length === 0 && <option value="">暂无集合</option>}
              {collections.map((collection) => (
                <option key={collection.id} value={collection.id}>
                  {collection.name}
                </option>
              ))}
            </select>
            <button
              type="button"
              className="secondary-button"
              disabled={!targetCollection || saving || curlBlocked}
              title={targetCollection ? "Ctrl / ⌘ + S" : "请先在左侧新建集合"}
              onClick={() => onSaveAs(targetCollection)}
            >
              另存为新请求
            </button>
          </div>
        )}
        <button type="button" className="secondary-button" onClick={onExportCurl}>
          导出 cURL
        </button>
        {dirty && <span className="dirty-pill">未保存修改</span>}
        {tlsSkipped && (
          <span
            className="tls-warning-pill"
            data-testid="tls-skip-warning"
            title="当前请求将跳过 TLS 证书校验，仅建议用于本地自签证书调试"
          >
            ⚠ 已跳过 TLS 校验
          </span>
        )}
        {curlBlocked && (
          <span className="blocked-pill" data-testid="curl-blocked-pill">
            已阻止发送
          </span>
        )}
      </div>

      <div className="request-line">
        <select
          aria-label="请求方法"
          className={`method-select method-${draft.method.toLowerCase()}`}
          value={draft.method}
          onChange={(event) => patch({ method: event.target.value as Request["method"] })}
        >
          {HTTP_METHODS.map((method) => (
            <option key={method} value={method}>
              {method}
            </option>
          ))}
        </select>
        <VariableInput
          wrapperClassName="url-input-wrapper"
          className="url-input"
          autoFocus={draftKind === "new"}
          autoComplete="off"
          spellCheck={false}
          variableScope={variableScope}
          onAddMissingVariable={onAddMissingVariable}
          canAddToEnvironment={canAddToEnvironment}
          canAddToCollection={canAddToCollection}
          onKeyDown={(event) => {
            if (
              event.key === "Enter" &&
              !event.nativeEvent.isComposing &&
              !event.ctrlKey &&
              !event.metaKey &&
              !event.shiftKey &&
              !event.altKey
            ) {
              event.preventDefault();
              if (!event.repeat && !loading && !curlBlocked) onSend();
            }
          }}
          onPaste={(event) => {
            const pasted = event.clipboardData?.getData("text") ?? "";
            if (isCurlCommand(pasted) && onImportCurlPaste) {
              event.preventDefault();
              setPendingCurlPaste(pasted.trim());
              setPasteCurlError(null);
            }
          }}
          aria-label="请求 URL"
          value={urlText}
          placeholder="https://example.com/{{path}} 或 {{baseUrl}}/me"
          onChange={handleUrlChange}
        />
        {loading ? (
          <button type="button" className="danger-button" onClick={onCancel}>
            取消请求
          </button>
        ) : (
          <button
            type="button"
            className="primary-button"
            disabled={curlBlocked}
            title={curlBlocked ? "cURL 导入存在未处理警告，已阻止发送" : "Ctrl / ⌘ + Enter"}
            onClick={onSend}
          >
            发送
          </button>
        )}
      </div>

      {pendingCurlPaste && (
        <div
          className="banner info curl-paste-banner"
          role="status"
          data-testid="curl-paste-banner"
        >
          <div className="curl-paste-summary">
            <strong>检测到 cURL 命令</strong>
            <span>是否解析并载入当前请求草稿？</span>
          </div>
          {pasteCurlError && (
            <p className="curl-paste-error" role="alert">
              解析失败：{pasteCurlError}
            </p>
          )}
          <div className="button-row">
            <button
              type="button"
              className="primary-button small"
              disabled={pastingCurl}
              onClick={() => void confirmPasteCurl()}
            >
              {pastingCurl ? "解析中…" : "解析并载入"}
            </button>
            <button
              type="button"
              className="secondary-button small"
              onClick={() => {
                const raw = pendingCurlPaste;
                setPendingCurlPaste(null);
                setPasteCurlError(null);
                handleUrlChange(raw);
              }}
            >
              仍作为 URL 粘贴
            </button>
            <button
              type="button"
              className="link-button"
              onClick={() => {
                setPendingCurlPaste(null);
                setPasteCurlError(null);
              }}
            >
              忽略
            </button>
          </div>
        </div>
      )}

      <div className="tabs" role="tablist" aria-label="请求配置">
        {(
          [
            ["params", "参数", enabledQueryCount, false],
            ["headers", "请求头", enabledHeaderCount, false],
            ["body", "请求体", 0, hasBodyConfig],
            ["auth", "鉴权", 0, hasAuthConfig],
            ["scripts", "脚本", scriptCount, false],
            ["settings", "设置", 0, hasSettingsOverride],
          ] as [EditorTab, string, number, boolean][]
        ).map(([key, label, count, showDot]) => (
          <button
            key={key}
            type="button"
            role="tab"
            aria-selected={tab === key}
            className={`tab-button ${tab === key ? "active" : ""}`}
            onClick={() => setTab(key)}
          >
            <span>{label}</span>
            {count > 0 && (
              <span
                className="tab-count-badge"
                aria-hidden="true"
                data-testid={`tab-badge-${key}`}
              >
                {count}
              </span>
            )}
            {showDot && (
              <span
                className="tab-config-dot"
                aria-hidden="true"
                data-testid={`tab-dot-${key}`}
              />
            )}
          </button>
        ))}
      </div>

      <div className="tab-content" role="tabpanel">
        {tab === "params" && (
          <ParamListEditor
            params={displayedQuery}
            onChange={updateQuery}
            kindLabel="参数"
            emptyText="暂无查询参数"
            bulkSeparator="="
            variableScope={variableScope}
            onAddMissingVariable={onAddMissingVariable}
            canAddToEnvironment={canAddToEnvironment}
            canAddToCollection={canAddToCollection}
          />
        )}
        {tab === "headers" && (
          <ParamListEditor
            params={draft.headers}
            onChange={updateHeaders}
            kindLabel="请求头"
            emptyText="暂无请求头"
            suggestHeaders
            bulkSeparator=":"
            variableScope={variableScope}
            onAddMissingVariable={onAddMissingVariable}
            canAddToEnvironment={canAddToEnvironment}
            canAddToCollection={canAddToCollection}
          />
        )}
        {tab === "body" && (
          <div className="body-editor">
            <label className="field">
              <span>请求体类型</span>
              <select
                aria-label="请求体类型"
                value={draft.body.type}
                onChange={(event) =>
                  updateBody(changeBodyType(event.target.value as RequestBody["type"]))
                }
              >
                <option value="none">无</option>
                <option value="raw">原始文本（JSON / XML / HTML / 文本）</option>
                <option value="url_encoded">urlencoded 表单</option>
                <option value="multipart">multipart 表单（含文件）</option>
                <option value="binary">二进制文件（Binary）</option>
              </select>
            </label>
            {draft.body.type === "raw" && (
              <>
                <div className="raw-format-bar">
                  <div className="segmented-control" role="group" aria-label="原始文本格式预设">
                    {RAW_FORMAT_PRESETS.map((preset) => (
                      <button
                        key={preset.id}
                        type="button"
                        aria-pressed={activeRawPresetId === preset.id}
                        className={`segmented-option${activeRawPresetId === preset.id ? " active" : ""}`}
                        onClick={() =>
                          updateBody({
                            type: "raw",
                            content_type: preset.contentType,
                            text: draft.body.type === "raw" ? draft.body.text : "",
                          })
                        }
                      >
                        {preset.label}
                      </button>
                    ))}
                  </div>
                  <label className="field raw-content-type-field">
                    <span>Content-Type</span>
                    <input
                      aria-label="请求体 Content-Type"
                      value={draft.body.content_type}
                      placeholder="application/json"
                      onChange={(event) =>
                        updateBody({
                          type: "raw",
                          content_type: event.target.value,
                          text: draft.body.type === "raw" ? draft.body.text : "",
                        })
                      }
                    />
                  </label>
                </div>

                <div className="field">
                  <div className="editor-field-head">
                    <span>请求体内容</span>
                    <div className="button-row">
                      <button
                        type="button"
                        className="secondary-button small"
                        onClick={formatBody}
                        disabled={!draft.body.text.trim()}
                      >
                        格式化 JSON
                      </button>
                      <button
                        type="button"
                        className="secondary-button small"
                        aria-label="查找请求体内容"
                        onClick={() => bodyEditorRef.current?.openSearch()}
                      >
                        查找
                      </button>
                    </div>
                  </div>
                  <CodeEditor
                    ref={bodyEditorRef}
                    language={rawLang}
                    ariaLabel="请求体内容"
                    value={draft.body.text}
                    placeholder={'{"key": "{{value}}"}'}
                    minHeight={180}
                    maxHeight={420}
                    variableScope={variableScope}
                    onAddMissingVariable={onAddMissingVariable}
                    canAddToEnvironment={canAddToEnvironment}
                    canAddToCollection={canAddToCollection}
                    dataTestId="raw-body-editor"
                    onChange={(text) =>
                      updateBody({
                        type: "raw",
                        content_type:
                          draft.body.type === "raw" ? draft.body.content_type : "application/json",
                        text,
                      })
                    }
                  />
                </div>
                {jsonError && (
                  <span role="alert" className="hint error-text">
                    {jsonError}
                  </span>
                )}
              </>
            )}
            {draft.body.type === "url_encoded" && (
              <ParamListEditor
                params={draft.body.params}
                onChange={(params) => updateBody({ type: "url_encoded", params })}
                kindLabel="表单参数"
                emptyText="暂无表单字段"
                bulkSeparator="="
                variableScope={variableScope}
                onAddMissingVariable={onAddMissingVariable}
                canAddToEnvironment={canAddToEnvironment}
                canAddToCollection={canAddToCollection}
              />
            )}
            {draft.body.type === "multipart" && (
              <MultipartEditor
                parts={draft.body.parts}
                variableScope={variableScope}
                onAddMissingVariable={onAddMissingVariable}
                canAddToEnvironment={canAddToEnvironment}
                canAddToCollection={canAddToCollection}
                onPickFile={onPickFile}
                onChange={(parts) => updateBody({ type: "multipart", parts })}
              />
            )}
            {draft.body.type === "binary" && (
              <div className="binary-body-editor" data-testid="binary-body-editor">
                <div className="field">
                  <span>二进制文件路径</span>
                  <div className="binary-file-row">
                    <VariableInput
                      aria-label="二进制文件路径"
                      value={draft.body.path}
                      placeholder="选择本地文件或输入路径（支持 {{变量}}）"
                      variableScope={variableScope}
                      onAddMissingVariable={onAddMissingVariable}
                      canAddToEnvironment={canAddToEnvironment}
                      canAddToCollection={canAddToCollection}
                      onChange={(path) =>
                        updateBody({
                          type: "binary",
                          path,
                          content_type:
                            draft.body.type === "binary" ? draft.body.content_type : null,
                        })
                      }
                    />
                    {onPickBinaryFile && (
                      <button
                        type="button"
                        className="secondary-button"
                        onClick={onPickBinaryFile}
                      >
                        选择二进制文件
                      </button>
                    )}
                    {draft.body.path && (
                      <button
                        type="button"
                        className="link-button danger"
                        onClick={() =>
                          updateBody({
                            type: "binary",
                            path: "",
                            content_type:
                              draft.body.type === "binary" ? draft.body.content_type : null,
                          })
                        }
                      >
                        清除
                      </button>
                    )}
                  </div>
                </div>
                <label className="field">
                  <span>Content-Type（可选）</span>
                  <VariableInput
                    aria-label="二进制 Content-Type"
                    value={draft.body.content_type ?? ""}
                    placeholder="留空按文件扩展名自动推断，默认 application/octet-stream"
                    variableScope={variableScope}
                    onAddMissingVariable={onAddMissingVariable}
                    canAddToEnvironment={canAddToEnvironment}
                    canAddToCollection={canAddToCollection}
                    onChange={(contentType) =>
                      updateBody({
                        type: "binary",
                        path: draft.body.type === "binary" ? draft.body.path : "",
                        content_type: contentType.trim() ? contentType : null,
                      })
                    }
                  />
                </label>
                <p className="hint">
                  发送时直接读取本地文件原始字节上传，若未在请求头指定 Content-Type 将优先使用此处设置或按扩展名推断。
                </p>
              </div>
            )}
          </div>
        )}
        {tab === "auth" && (
          <AuthEditor
            auth={draft.auth}
            onChange={(auth) => patch({ auth })}
            effective={effectiveAuthValue}
            inheritLabel={inheritLabel}
            variableScope={variableScope}
            onAddMissingVariable={onAddMissingVariable}
            canAddToEnvironment={canAddToEnvironment}
            canAddToCollection={canAddToCollection}
          />
        )}
        {tab === "scripts" && (
          <ScriptsEditor scripts={draft.scripts} onChange={(scripts) => patch({ scripts })} />
        )}
        {tab === "settings" && (
          <div className="request-settings-panel">
            <label className="field">
              <span>请求超时（毫秒）</span>
              <input
                aria-label="请求超时（毫秒）"
                type="number"
                min={0}
                step={1}
                placeholder="沿用工作区默认值"
                value={draft.timeout_ms ?? ""}
                onChange={(event) => {
                  const { value, valueAsNumber } = event.target;
                  if (value === "") patch({ timeout_ms: null });
                  else if (Number.isSafeInteger(valueAsNumber) && valueAsNumber >= 0) {
                    patch({ timeout_ms: valueAsNumber });
                  }
                }}
              />
              <span className="hint">
                留空使用工作区设置，0 表示不限制时长。保存后批量运行和 CLI 也会使用该值。
              </span>
            </label>

            <section className="settings-group" aria-label="单请求网络传输覆盖">
              <h3>HTTP 传输与重定向（单请求覆盖）</h3>
              <div className="field-row">
                <label className="field">
                  <span>跟随 HTTP 重定向</span>
                  <select
                    aria-label="单请求跟随重定向"
                    value={triStateToString(draft.http_options?.follow_redirects)}
                    onChange={(event) =>
                      updateHttpOptions({
                        follow_redirects: stringToTriState(event.target.value),
                      })
                    }
                  >
                    <option value="inherit">
                      沿用工作区默认（
                      {(workspaceSettings?.follow_redirects ?? true) ? "开启" : "关闭"}）
                    </option>
                    <option value="true">开启</option>
                    <option value="false">关闭（返回 3xx 原样）</option>
                  </select>
                </label>

                <label className="field">
                  <span>最大重定向次数</span>
                  <input
                    aria-label="单请求最大重定向次数"
                    type="number"
                    min={0}
                    max={50}
                    step={1}
                    placeholder={`沿用默认（${workspaceSettings?.max_redirects ?? 10}）`}
                    value={draft.http_options?.max_redirects ?? ""}
                    onChange={(event) => {
                      const { value, valueAsNumber } = event.target;
                      if (value === "") {
                        updateHttpOptions({ max_redirects: null });
                      } else if (
                        Number.isSafeInteger(valueAsNumber) &&
                        valueAsNumber >= 0 &&
                        valueAsNumber <= 50
                      ) {
                        updateHttpOptions({ max_redirects: valueAsNumber });
                      }
                    }}
                  />
                </label>
              </div>

              <label className="field">
                <span>TLS 证书校验</span>
                <select
                  aria-label="单请求 TLS 校验"
                  value={triStateToString(draft.http_options?.verify_tls)}
                  onChange={(event) =>
                    updateHttpOptions({
                      verify_tls: stringToTriState(event.target.value),
                    })
                  }
                >
                  <option value="inherit">
                    沿用工作区默认（{(workspaceSettings?.verify_tls ?? true) ? "严格校验" : "跳过校验"}）
                  </option>
                  <option value="true">严格校验（推荐）</option>
                  <option value="false">跳过校验（仅限本地自签证书）</option>
                </select>
              </label>
              {tlsSkipped && (
                <div className="banner warning" role="status">
                  安全提示：当前请求将跳过 TLS 证书校验，仅建议在本地自签开发环境使用。
                </div>
              )}

              <label className="field">
                <span>代理设置</span>
                <select
                  aria-label="单请求代理模式"
                  value={proxyModeValue}
                  onChange={(event) => {
                    const mode = event.target.value as "inherit" | ProxyMode;
                    if (mode === "inherit") {
                      updateProxy(null);
                    } else if (mode === "custom") {
                      updateProxy({
                        mode: "custom",
                        url: customProxy?.url ?? "",
                        username: customProxy?.username ?? null,
                        password: customProxy?.password ?? null,
                        no_proxy: customProxy?.no_proxy ?? null,
                      });
                    } else {
                      updateProxy({ mode });
                    }
                  }}
                >
                  <option value="inherit">沿用工作区默认</option>
                  <option value="system">跟随系统代理</option>
                  <option value="direct">直连（禁用代理）</option>
                  <option value="custom">自定义代理（HTTP / HTTPS / SOCKS5）</option>
                </select>
              </label>

              {customProxy && (
                <div className="proxy-custom-fields">
                  <label className="field">
                    <span>代理 URL</span>
                    <input
                      aria-label="单请求代理 URL"
                      value={customProxy.url ?? ""}
                      placeholder="http://127.0.0.1:7890 或 socks5://127.0.0.1:1080"
                      onChange={(event) =>
                        updateProxy({ ...customProxy, url: event.target.value })
                      }
                    />
                  </label>
                  <div className="field-row">
                    <label className="field">
                      <span>代理用户名（可选）</span>
                      <input
                        aria-label="单请求代理用户名"
                        value={customProxy.username ?? ""}
                        onChange={(event) =>
                          updateProxy({
                            ...customProxy,
                            username: event.target.value || null,
                          })
                        }
                      />
                    </label>
                    <label className="field">
                      <span>代理密码（可选，自动脱敏）</span>
                      <div className="secret-input-row">
                        <input
                          aria-label="单请求代理密码"
                          type={showProxyPassword ? "text" : "password"}
                          value={customProxy.password ?? ""}
                          onChange={(event) =>
                            updateProxy({
                              ...customProxy,
                              password: event.target.value || null,
                            })
                          }
                        />
                        <button
                          type="button"
                          className="secondary-button small secret-toggle-button"
                          aria-label={showProxyPassword ? "隐藏单请求代理密码" : "显示单请求代理密码"}
                          onClick={() => setShowProxyPassword((v) => !v)}
                        >
                          {showProxyPassword ? "隐藏" : "显示"}
                        </button>
                      </div>
                    </label>
                  </div>
                  <label className="field">
                    <span>绕过代理主机列表（no_proxy，可选）</span>
                    <input
                      aria-label="单请求绕过代理列表"
                      value={customProxy.no_proxy ?? ""}
                      placeholder="localhost,127.0.0.1,.internal"
                      onChange={(event) =>
                        updateProxy({
                          ...customProxy,
                          no_proxy: event.target.value || null,
                        })
                      }
                    />
                  </label>
                </div>
              )}
            </section>

            <section className="settings-group" aria-label="单请求 Cookie 覆盖">
              <h3>Cookie 自动管理（单请求覆盖）</h3>
              <div className="field-row">
                <label className="field">
                  <span>自动发送 Cookie</span>
                  <select
                    aria-label="单请求自动发送 Cookie"
                    value={triStateToString(draft.http_options?.auto_send_cookies)}
                    onChange={(event) =>
                      updateHttpOptions({
                        auto_send_cookies: stringToTriState(event.target.value),
                      })
                    }
                  >
                    <option value="inherit">
                      沿用工作区默认（
                      {(workspaceSettings?.auto_send_cookies ?? true) ? "开启" : "关闭"}）
                    </option>
                    <option value="true">开启</option>
                    <option value="false">关闭</option>
                  </select>
                </label>

                <label className="field">
                  <span>自动保存响应 Cookie</span>
                  <select
                    aria-label="单请求自动保存响应 Cookie"
                    value={triStateToString(draft.http_options?.auto_store_cookies)}
                    onChange={(event) =>
                      updateHttpOptions({
                        auto_store_cookies: stringToTriState(event.target.value),
                      })
                    }
                  >
                    <option value="inherit">
                      沿用工作区默认（
                      {(workspaceSettings?.auto_store_cookies ?? true) ? "开启" : "关闭"}）
                    </option>
                    <option value="true">开启</option>
                    <option value="false">关闭</option>
                  </select>
                </label>
              </div>
            </section>
          </div>
        )}
      </div>
    </section>
  );
}
