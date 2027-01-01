import { useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  ChevronRight,
  Code2,
  Eye,
  EyeOff,
  FileText,
  FolderOpen,
  Pencil,
  Plus,
  RotateCcw,
  Save,
  Search,
  Send,
  Sparkles,
  Trash2,
  X,
} from "lucide-react";

import { formatJsonText, normalizeError } from "../lib";
import {
  HTTP_METHODS,
  type Auth,
  type Collection,
  type CurlWarning,
  type FormPart,
  type HttpMethod,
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
  syncPathParamsWithUrl,
  syncUrlToQuery,
} from "../urlQuery";
import type { ResolvedVariable } from "../variables";
import { AuthEditor } from "./AuthEditor";
import { CodeEditor, languageFromContentType, type CodeEditorHandle } from "./CodeEditor";
import { ParamListEditor, PathParamListEditor } from "./KeyValueEditor";
import { MarkdownNotePanel } from "./MarkdownNotePanel";
import { ScriptsEditor } from "./ScriptsEditor";
import { SelectMenu, type SelectOption } from "./ui/SelectMenu";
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

const METHOD_OPTIONS: readonly SelectOption<HttpMethod>[] = HTTP_METHODS.map((method) => ({
  value: method,
  label: method,
  className: `method-text-${method.toLowerCase()}`,
}));

const BODY_TYPE_OPTIONS: readonly SelectOption<RequestBody["type"]>[] = [
  { value: "none", label: "无" },
  { value: "raw", label: "原始文本（JSON / XML / HTML / 文本）" },
  { value: "url_encoded", label: "urlencoded 表单" },
  { value: "multipart", label: "multipart 表单（含文件）" },
  { value: "binary", label: "二进制文件（Binary）" },
];

const MULTIPART_TYPE_OPTIONS: readonly SelectOption<"field" | "file">[] = [
  { value: "field", label: "文本字段" },
  { value: "file", label: "文件" },
];

const PROXY_MODE_OPTIONS: readonly SelectOption<"inherit" | ProxyMode>[] = [
  { value: "inherit", label: "沿用工作区默认" },
  { value: "system", label: "跟随系统代理" },
  { value: "direct", label: "直连（禁用代理）" },
  { value: "custom", label: "自定义代理（HTTP / HTTPS / SOCKS5）" },
];

interface RequestEditorProps {
  draft: Request;
  collectionId: string | null;
  breadcrumbSegments?: string[];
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
  onOpenSaveModal?: () => void;
  onSaveAs?: (collectionId: string) => void;
  onRevert?: () => void;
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
          <SelectMenu
            size="sm"
            ariaLabel={`表单部分类型 ${index + 1}`}
            value={part.type}
            options={MULTIPART_TYPE_OPTIONS}
            onChange={(nextType) =>
              update(
                index,
                nextType === "file"
                  ? { type: "file", key: part.key, path: "", enabled: part.enabled }
                  : { type: "field", key: part.key, value: "", enabled: part.enabled },
              )
            }
          />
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
                <FolderOpen size={13} strokeWidth={1.8} aria-hidden="true" />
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
            className="icon-mini-button danger"
            aria-label={`删除表单部分 ${index + 1}`}
            title="删除"
            onClick={() => onChange(parts.filter((_, i) => i !== index))}
          >
            <Trash2 size={12} strokeWidth={1.9} aria-hidden="true" />
          </button>
        </div>
      ))}
      <div className="button-row">
        <button
          type="button"
          className="secondary-button small"
          onClick={() =>
            onChange([...parts, { type: "field", key: "", value: "", enabled: true }])
          }
        >
          <Plus size={13} strokeWidth={2} aria-hidden="true" />
          添加表单字段
        </button>
        <button
          type="button"
          className="secondary-button small"
          onClick={() =>
            onChange([
              ...parts,
              { type: "file", key: "", path: "", enabled: true, content_type: null },
            ])
          }
        >
          <Plus size={13} strokeWidth={2} aria-hidden="true" />
          添加文件
        </button>
      </div>
    </div>
  );
}

export function RequestEditor({
  draft,
  collectionId,
  breadcrumbSegments = [],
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
  onOpenSaveModal,
  onSaveAs,
  onRevert,
  onAckCurlWarnings,
  onExportCurl,
}: RequestEditorProps) {
  const [tab, setTab] = useState<EditorTab>("params");
  const [showDescription, setShowDescription] = useState(false);
  const [jsonError, setJsonError] = useState<string | null>(null);
  const [pendingCurlPaste, setPendingCurlPaste] = useState<string | null>(null);
  const [pastingCurl, setPastingCurl] = useState(false);
  const [pasteCurlError, setPasteCurlError] = useState<string | null>(null);
  const [showProxyPassword, setShowProxyPassword] = useState(false);
  const [editingTitle, setEditingTitle] = useState<string | null>(null);
  const bodyEditorRef = useRef<CodeEditorHandle | null>(null);
  const titleInputRef = useRef<HTMLInputElement | null>(null);
  const editingTitleRef = useRef<string | null>(null);
  const cancelingTitleRef = useRef(false);
  const pendingSaveTitleRef = useRef<string | null>(null);
  editingTitleRef.current = editingTitle;

  // Bidirectional URL <-> Query & Path Params derived synchronously at render time.
  const displayedQuery = useMemo(
    () => mergeLegacyUrlQuery(draft.url, draft.query),
    [draft.url, draft.query],
  );
  const displayedPathParams = useMemo(
    () => syncPathParamsWithUrl(draft.url, draft.path_params),
    [draft.url, draft.path_params],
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

  const commitTitleEdit = () => {
    const currentEditing = editingTitleRef.current;
    if (currentEditing === null) return false;
    editingTitleRef.current = null;
    setEditingTitle(null);
    if (currentEditing !== draft.name) {
      patch({ name: currentEditing });
      return true;
    }
    return false;
  };

  const handleUrlChange = (nextRawUrl: string) => {
    const synced = syncUrlToQuery(nextRawUrl, displayedQuery);
    const nextPathParams = syncPathParamsWithUrl(synced.url, draft.path_params);
    setLocalUrlEdit({ url: synced.url, query: synced.query, raw: nextRawUrl });
    patch({ url: synced.url, query: synced.query, path_params: nextPathParams });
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

  const updatePathParams = (pathParams: Param[]) => {
    patch({ path_params: pathParams });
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

  const handleSaveTemporary = () => {
    if (onOpenSaveModal) {
      onOpenSaveModal();
      return;
    }
    const fallbackId = collections[0]?.id;
    if (fallbackId && onSaveAs) {
      onSaveAs(fallbackId);
    }
  };

  useEffect(() => {
    if (pendingSaveTitleRef.current === null || draft.name !== pendingSaveTitleRef.current) {
      return;
    }
    pendingSaveTitleRef.current = null;
    if (collectionId) onSave();
    else handleSaveTemporary();
  }, [collectionId, collections, draft.name, onOpenSaveModal, onSave, onSaveAs]);

  // If the user presses Ctrl/⌘+S while actively inline-renaming the breadcrumb
  // title, commit the local title draft first before triggering Save so the
  // newly typed name is persisted (works even when App's global useShortcuts
  // owns shortcuts with shortcutsEnabled={false}).
  useEffect(() => {
    if (editingTitle === null) return;
    const handleCommitBeforeSave = (event: KeyboardEvent) => {
      if (
        event.defaultPrevented ||
        event.isComposing ||
        event.altKey ||
        event.shiftKey ||
        !(event.ctrlKey || event.metaKey) ||
        event.key.toLowerCase() !== "s"
      ) {
        return;
      }
      if (event.repeat || saving || curlBlocked) return;
      const pendingTitle = editingTitleRef.current;
      if (pendingTitle !== null && pendingTitle !== draft.name) {
        event.preventDefault();
        event.stopImmediatePropagation();
        pendingSaveTitleRef.current = pendingTitle;
        commitTitleEdit();
        titleInputRef.current?.blur();
      }
    };
    window.addEventListener("keydown", handleCommitBeforeSave, true);
    return () => window.removeEventListener("keydown", handleCommitBeforeSave, true);
  }, [curlBlocked, draft, editingTitle, onChange, saving]);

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
        else handleSaveTemporary();
      }
    };
    window.addEventListener("keydown", handleShortcut);
    return () => window.removeEventListener("keydown", handleShortcut);
  }, [
    collectionId,
    collections,
    curlBlocked,
    loading,
    onOpenSaveModal,
    onSave,
    onSaveAs,
    onSend,
    saving,
    shortcutsEnabled,
  ]);

  // Tab indicator counts / dots
  const enabledQueryCount = displayedQuery.filter((p) => p.enabled && p.key.trim() !== "").length;
  const totalParamCount = enabledQueryCount + displayedPathParams.length;
  const enabledHeaderCount = draft.headers.filter((h) => h.enabled && h.key.trim() !== "").length;
  const hasBodyConfig = draft.body.type !== "none";
  const hasAuthConfig = draft.auth.type !== "inherit" && draft.auth.type !== "none";
  const scriptCount = draft.scripts.events.length;
  const hasSettingsOverride =
    draft.timeout_ms !== undefined && draft.timeout_ms !== null
      ? true
      : hasHttpOptionOverrides(draft.http_options);
  const hasDescription = Boolean(draft.description?.trim());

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

  const fillTabContent =
    (tab === "body" && draft.body.type === "raw") ||
    (tab === "scripts" && draft.scripts.events.length === 1);

  const followRedirectOptions = useMemo<SelectOption<"inherit" | "true" | "false">[]>(
    () => [
      {
        value: "inherit",
        label: `沿用工作区默认（${(workspaceSettings?.follow_redirects ?? true) ? "开启" : "关闭"}）`,
      },
      { value: "true", label: "开启" },
      { value: "false", label: "关闭（返回 3xx 原样）" },
    ],
    [workspaceSettings?.follow_redirects],
  );

  const verifyTlsOptions = useMemo<SelectOption<"inherit" | "true" | "false">[]>(
    () => [
      {
        value: "inherit",
        label: `沿用工作区默认（${(workspaceSettings?.verify_tls ?? true) ? "严格校验" : "跳过校验"}）`,
      },
      { value: "true", label: "严格校验（推荐）" },
      { value: "false", label: "跳过校验（仅限本地自签证书）" },
    ],
    [workspaceSettings?.verify_tls],
  );

  const autoSendCookiesOptions = useMemo<SelectOption<"inherit" | "true" | "false">[]>(
    () => [
      {
        value: "inherit",
        label: `沿用工作区默认（${(workspaceSettings?.auto_send_cookies ?? true) ? "开启" : "关闭"}）`,
      },
      { value: "true", label: "开启" },
      { value: "false", label: "关闭" },
    ],
    [workspaceSettings?.auto_send_cookies],
  );

  const autoStoreCookiesOptions = useMemo<SelectOption<"inherit" | "true" | "false">[]>(
    () => [
      {
        value: "inherit",
        label: `沿用工作区默认（${(workspaceSettings?.auto_store_cookies ?? true) ? "开启" : "关闭"}）`,
      },
      { value: "true", label: "开启" },
      { value: "false", label: "关闭" },
    ],
    [workspaceSettings?.auto_store_cookies],
  );

  const draftKindBadge =
    draftKind === "history"
      ? "历史草稿"
      : draftKind === "curl"
        ? "cURL 草稿"
        : "临时请求";

  return (
    <section className="request-editor" aria-label="请求编辑">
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
              <button type="button" className="secondary-button small" onClick={onAckCurlWarnings}>
                确认警告并解除阻止
              </button>
            </div>
          ) : (
            <span className="hint">已确认警告，可编辑请求后发送。</span>
          )}
        </div>
      )}

      {/* Single-line Breadcrumb Header & Compact Action Bar */}
      <header className="request-breadcrumb-bar" data-testid="request-breadcrumb-bar">
        <nav className="request-breadcrumb" aria-label="请求路径">
          {collectionId && breadcrumbSegments.length > 0 ? (
            breadcrumbSegments.map((segment, idx) => (
              <span key={`${idx}-${segment}`} className="breadcrumb-node">
                <span className="breadcrumb-segment" title={segment}>
                  {segment}
                </span>
                <ChevronRight
                  size={12}
                  strokeWidth={2}
                  className="breadcrumb-sep"
                  aria-hidden="true"
                />
              </span>
            ))
          ) : (
            <span className="breadcrumb-node">
              <span className={`breadcrumb-draft-tag kind-${draftKind}`}>
                {draftKindBadge}
              </span>
              <ChevronRight
                size={12}
                strokeWidth={2}
                className="breadcrumb-sep"
                aria-hidden="true"
              />
            </span>
          )}

          <span
            className="breadcrumb-title-wrap"
            title="点击即可内联重命名请求（Enter 确认，Esc 撤销本次编辑）"
          >
            <span
              className="breadcrumb-title-sizer"
              data-value={(editingTitle ?? draft.name) || "未命名请求"}
            >
              <input
                ref={titleInputRef}
                className="breadcrumb-title-input"
                aria-label="请求名称"
                value={editingTitle ?? draft.name}
                placeholder="未命名请求"
                onFocus={() => {
                  cancelingTitleRef.current = false;
                  editingTitleRef.current = draft.name;
                  setEditingTitle(draft.name);
                }}
                onBlur={() => {
                  if (cancelingTitleRef.current) {
                    cancelingTitleRef.current = false;
                    return;
                  }
                  commitTitleEdit();
                }}
                onKeyDown={(event) => {
                  if (event.nativeEvent.isComposing) return;
                  if (event.key === "Enter") {
                    event.preventDefault();
                    commitTitleEdit();
                    event.currentTarget.blur();
                  } else if (event.key === "Escape") {
                    event.preventDefault();
                    event.stopPropagation();
                    cancelingTitleRef.current = true;
                    editingTitleRef.current = null;
                    setEditingTitle(null);
                    event.currentTarget.blur();
                  }
                }}
                onChange={(event) => {
                  const nextName = event.target.value;
                  if (editingTitleRef.current !== null) {
                    editingTitleRef.current = nextName;
                    setEditingTitle(nextName);
                  } else {
                    patch({ name: nextName });
                  }
                }}
              />
            </span>
            <button
              type="button"
              className="breadcrumb-rename-hint"
              aria-label="内联重命名请求"
              tabIndex={-1}
              onClick={() => {
                titleInputRef.current?.focus();
                titleInputRef.current?.select();
              }}
            >
              <Pencil size={11} strokeWidth={1.9} aria-hidden="true" />
            </button>
          </span>
        </nav>

        <div className="request-header-actions">
          {dirty && <span className="dirty-pill">未保存修改</span>}
          {tlsSkipped && (
            <span
              className="tls-warning-pill"
              data-testid="tls-skip-warning"
              title="当前请求将跳过 TLS 证书校验，仅建议用于本地自签证书调试"
            >
              <AlertTriangle size={12} strokeWidth={2} aria-hidden="true" />
              已跳过 TLS 校验
            </span>
          )}
          {curlBlocked && (
            <span className="blocked-pill" data-testid="curl-blocked-pill">
              已阻止发送
            </span>
          )}

          {dirty && collectionId && onRevert && (
            <button
              type="button"
              className="icon-action-btn"
              aria-label="还原修改"
              title="还原到上次已保存状态"
              onClick={onRevert}
            >
              <RotateCcw size={13} strokeWidth={1.9} aria-hidden="true" />
              <span className="icon-action-label">还原修改</span>
            </button>
          )}

          {collectionId ? (
            <button
              type="button"
              className={`icon-action-btn${dirty ? " is-dirty-save" : ""}`}
              aria-label="保存请求"
              disabled={saving}
              title="保存请求 (Ctrl / ⌘ + S)"
              onClick={onSave}
            >
              <Save size={13} strokeWidth={1.9} aria-hidden="true" />
              <span className="icon-action-label">保存</span>
            </button>
          ) : (
            <button
              type="button"
              className="icon-action-btn is-dirty-save"
              aria-label="保存到集合"
              disabled={saving || curlBlocked}
              title="保存到集合与文件夹 (Ctrl / ⌘ + S)"
              onClick={handleSaveTemporary}
            >
              <Save size={13} strokeWidth={1.9} aria-hidden="true" />
              <span className="icon-action-label">保存</span>
            </button>
          )}

          <button
            type="button"
            className="icon-action-btn"
            aria-label="代码片段"
            title="生成代码片段 / 导出 cURL"
            onClick={onExportCurl}
          >
            <Code2 size={14} strokeWidth={1.85} aria-hidden="true" />
          </button>

          <button
            type="button"
            className={`icon-action-btn${showDescription ? " active" : ""}`}
            aria-label="请求说明"
            aria-pressed={showDescription}
            title={showDescription ? "收起请求说明 (Markdown)" : "展开请求说明 (Markdown)"}
            onClick={() => setShowDescription((open) => !open)}
          >
            <FileText size={14} strokeWidth={1.85} aria-hidden="true" />
            {hasDescription && (
              <span className="action-indicator-dot" aria-hidden="true" data-testid="description-dot" />
            )}
          </button>
        </div>
      </header>

      {/* Unified Capsule Request Bar */}
      <div className="request-capsule-bar" data-testid="request-capsule-bar">
        <SelectMenu
          ariaLabel="请求方法"
          className="capsule-method-select"
          triggerClassName={`capsule-method-trigger method-text-${draft.method.toLowerCase()}`}
          value={draft.method}
          options={METHOD_OPTIONS}
          onChange={(method) => patch({ method })}
        />
        <span className="capsule-divider" aria-hidden="true" />
        <VariableInput
          wrapperClassName="url-input-wrapper capsule-url-wrapper"
          className="url-input capsule-url-input"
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
          placeholder="https://api.example.com/users/:userId 或 {{baseUrl}}/me"
          onChange={handleUrlChange}
        />
        {loading ? (
          <button
            type="button"
            className="capsule-send-btn danger"
            onClick={onCancel}
          >
            <X size={14} strokeWidth={2.1} aria-hidden="true" />
            取消请求
          </button>
        ) : (
          <button
            type="button"
            className="capsule-send-btn primary"
            disabled={curlBlocked}
            title={curlBlocked ? "cURL 导入存在未处理警告，已阻止发送" : "发送请求 (Ctrl / ⌘ + Enter)"}
            onClick={onSend}
          >
            <Send size={13} strokeWidth={2} aria-hidden="true" />
            发送
          </button>
        )}
      </div>

      {showDescription && (
        <MarkdownNotePanel
          compact
          value={draft.description ?? ""}
          onChange={(description) => patch({ description: description || null })}
          label="请求说明（Markdown）"
          ariaLabel="请求说明"
          rows={4}
          dataTestId="request-markdown-panel"
          onClose={() => setShowDescription(false)}
        />
      )}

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
            ["params", "参数", totalParamCount, false],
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

      <div
        className={`tab-content${fillTabContent ? " tab-content-fill" : ""}`}
        role="tabpanel"
      >
        {tab === "params" && (
          <div className="params-tab-stack">
            {displayedPathParams.length > 0 && (
              <section
                className="params-section path-params-section"
                aria-label="路径参数"
                data-testid="path-params-section"
              >
                <div className="params-section-head">
                  <div className="params-section-title">
                    <h3>路径参数</h3>
                    <span className="tab-count-badge">{displayedPathParams.length}</span>
                  </div>
                  <span className="params-section-hint">
                    自动同步 URL 中的 <code>:param</code>，发送时自动路径段编码
                  </span>
                </div>
                <PathParamListEditor
                  params={displayedPathParams}
                  onChange={updatePathParams}
                  variableScope={variableScope}
                  onAddMissingVariable={onAddMissingVariable}
                  canAddToEnvironment={canAddToEnvironment}
                  canAddToCollection={canAddToCollection}
                />
              </section>
            )}

            <section
              className="params-section query-params-section"
              aria-label="查询参数"
              data-testid="query-params-section"
            >
              {displayedPathParams.length > 0 && (
                <div className="params-section-head">
                  <div className="params-section-title">
                    <h3>查询参数</h3>
                    {enabledQueryCount > 0 && (
                      <span className="tab-count-badge">{enabledQueryCount}</span>
                    )}
                  </div>
                </div>
              )}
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
            </section>
          </div>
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
          <div className={`body-editor${draft.body.type === "raw" ? " fill-height" : ""}`}>
            <div className="body-top-controls">
              <div className="field body-type-field">
                <span>请求体类型</span>
                <SelectMenu
                  ariaLabel="请求体类型"
                  value={draft.body.type}
                  options={BODY_TYPE_OPTIONS}
                  onChange={(nextType) => updateBody(changeBodyType(nextType))}
                />
              </div>
              {draft.body.type === "raw" && (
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
              )}
            </div>

            {draft.body.type === "raw" && (
              <>
                <div className="field body-raw-editor-field">
                  <div className="editor-field-head">
                    <span>请求体内容</span>
                    <div className="button-row">
                      <button
                        type="button"
                        className="secondary-button small"
                        onClick={formatBody}
                        disabled={!draft.body.text.trim()}
                      >
                        <Sparkles size={12} strokeWidth={1.9} aria-hidden="true" />
                        格式化 JSON
                      </button>
                      <button
                        type="button"
                        className="secondary-button small"
                        aria-label="查找请求体内容"
                        onClick={() => bodyEditorRef.current?.openSearch()}
                      >
                        <Search size={12} strokeWidth={1.9} aria-hidden="true" />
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
                    minHeight={160}
                    fillHeight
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
                        <FolderOpen size={14} strokeWidth={1.8} aria-hidden="true" />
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
          <ScriptsEditor
            scripts={draft.scripts}
            fillHeight
            onChange={(scripts) => patch({ scripts })}
          />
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
                <div className="field">
                  <span>跟随 HTTP 重定向</span>
                  <SelectMenu
                    ariaLabel="单请求跟随重定向"
                    value={triStateToString(draft.http_options?.follow_redirects)}
                    options={followRedirectOptions}
                    onChange={(val) =>
                      updateHttpOptions({ follow_redirects: stringToTriState(val) })
                    }
                  />
                </div>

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

              <div className="field">
                <span>TLS 证书校验</span>
                <SelectMenu
                  ariaLabel="单请求 TLS 校验"
                  value={triStateToString(draft.http_options?.verify_tls)}
                  options={verifyTlsOptions}
                  onChange={(val) =>
                    updateHttpOptions({ verify_tls: stringToTriState(val) })
                  }
                />
              </div>
              {tlsSkipped && (
                <div className="banner warning" role="status">
                  安全提示：当前请求将跳过 TLS 证书校验，仅建议在本地自签开发环境使用。
                </div>
              )}

              <div className="field">
                <span>代理设置</span>
                <SelectMenu
                  ariaLabel="单请求代理模式"
                  value={proxyModeValue}
                  options={PROXY_MODE_OPTIONS}
                  onChange={(mode) => {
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
                />
              </div>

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
                          {showProxyPassword ? (
                            <EyeOff size={13} strokeWidth={1.8} aria-hidden="true" />
                          ) : (
                            <Eye size={13} strokeWidth={1.8} aria-hidden="true" />
                          )}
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
                <div className="field">
                  <span>自动发送 Cookie</span>
                  <SelectMenu
                    ariaLabel="单请求自动发送 Cookie"
                    value={triStateToString(draft.http_options?.auto_send_cookies)}
                    options={autoSendCookiesOptions}
                    onChange={(val) =>
                      updateHttpOptions({ auto_send_cookies: stringToTriState(val) })
                    }
                  />
                </div>

                <div className="field">
                  <span>自动保存响应 Cookie</span>
                  <SelectMenu
                    ariaLabel="单请求自动保存响应 Cookie"
                    value={triStateToString(draft.http_options?.auto_store_cookies)}
                    options={autoStoreCookiesOptions}
                    onChange={(val) =>
                      updateHttpOptions({ auto_store_cookies: stringToTriState(val) })
                    }
                  />
                </div>
              </div>
            </section>
          </div>
        )}
      </div>
    </section>
  );
}
