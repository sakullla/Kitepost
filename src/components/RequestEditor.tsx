import { useEffect, useState } from "react";

import { formatJsonText } from "../lib";
import { HTTP_METHODS, type Auth, type Collection, type CurlWarning, type FormPart, type Param, type Request, type RequestBody } from "../types";
import { AuthEditor } from "./AuthEditor";
import { ParamListEditor } from "./KeyValueEditor";
import { ScriptsEditor } from "./ScriptsEditor";

type EditorTab = "params" | "headers" | "body" | "auth" | "scripts" | "settings";

export type DraftKind = "collection" | "history" | "curl" | "new";

interface RequestEditorProps {
  draft: Request;
  collectionId: string | null;
  draftKind: DraftKind;
  dirty: boolean;
  collections: Collection[];
  effectiveAuthValue: Auth;
  inheritLabel: string;
  loading: boolean;
  saving: boolean;
  shortcutsEnabled: boolean;
  curlWarnings: CurlWarning[];
  curlBlocked: boolean;
  onChange: (draft: Request) => void;
  onPickFile: (index: number) => void;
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

function MultipartEditor({
  parts,
  onChange,
  onPickFile,
}: {
  parts: FormPart[];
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
            <input
              aria-label={`表单部分值 ${index + 1}`}
              value={part.value}
              placeholder="字段值"
              onChange={(event) => update(index, { value: event.target.value } as Partial<FormPart>)}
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
  loading,
  saving,
  shortcutsEnabled,
  curlWarnings,
  curlBlocked,
  onChange,
  onPickFile,
  onSend,
  onCancel,
  onSave,
  onSaveAs,
  onAckCurlWarnings,
  onExportCurl,
}: RequestEditorProps) {
  const [tab, setTab] = useState<EditorTab>("params");
  const [saveTarget, setSaveTarget] = useState<string>("");
  const [jsonError, setJsonError] = useState(false);

  const patch = (changes: Partial<Request>) => onChange({ ...draft, ...changes });

  const updateQuery = (query: Param[]) => patch({ query });
  const updateHeaders = (headers: Param[]) => patch({ headers });

  const setBody = (body: RequestBody) => patch({ body });

  const updateBody = (next: RequestBody) => {
    setJsonError(false);
    setBody(next);
  };

  const formatBody = () => {
    if (draft.body.type !== "raw") return;
    try {
      updateBody({ ...draft.body, text: formatJsonText(draft.body.text) });
    } catch {
      setJsonError(true);
    }
  };

  const targetCollection = collections.some((c) => c.id === saveTarget)
    ? saveTarget
    : collections[0]?.id ?? "";

  useEffect(() => {
    const handleShortcut = (event: KeyboardEvent) => {
      if (!shortcutsEnabled || event.defaultPrevented || event.isComposing || event.altKey ||
          event.shiftKey || !(event.ctrlKey || event.metaKey)) return;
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
  }, [collectionId, curlBlocked, loading, onSave, onSaveAs, onSend, saving, shortcutsEnabled, targetCollection]);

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
          <button type="button" className="secondary-button" disabled={saving} title="Ctrl / ⌘ + S" onClick={onSave}>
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
        {curlBlocked && (
          <span className="blocked-pill" data-testid="curl-blocked-pill">
            已阻止发送
          </span>
        )}
      </div>

      <div className="request-line">
        <select
          aria-label="请求方法"
          value={draft.method}
          onChange={(event) => patch({ method: event.target.value as Request["method"] })}
        >
          {HTTP_METHODS.map((method) => (
            <option key={method} value={method}>
              {method}
            </option>
          ))}
        </select>
        <input
          className="url-input"
          autoFocus={draftKind === "new"}
          autoComplete="off"
          spellCheck={false}
          onKeyDown={(event) => {
            if (event.key === "Enter" && !event.nativeEvent.isComposing &&
                !event.ctrlKey && !event.metaKey && !event.shiftKey && !event.altKey) {
              event.preventDefault();
              if (!event.repeat && !loading && !curlBlocked) onSend();
            }
          }}
          aria-label="请求 URL"
          value={draft.url}
          placeholder="https://example.com/{{path}} 或 {{baseUrl}}/me"
          onChange={(event) => patch({ url: event.target.value })}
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

      <div className="tabs" role="tablist" aria-label="请求配置">
        {(
          [
            ["params", "参数"],
            ["headers", "请求头"],
            ["body", "请求体"],
            ["auth", "鉴权"],
            ["scripts", "脚本"],
            ["settings", "设置"],
          ] as [EditorTab, string][]
        ).map(([key, label]) => (
          <button
            key={key}
            type="button"
            role="tab"
            aria-selected={tab === key}
            className={`tab-button ${tab === key ? "active" : ""}`}
            onClick={() => setTab(key)}
          >
            {label}
          </button>
        ))}
      </div>

      <div className="tab-content" role="tabpanel">
        {tab === "params" && (
          <ParamListEditor
            params={draft.query}
            onChange={updateQuery}
            kindLabel="参数"
            emptyText="暂无查询参数"
          />
        )}
        {tab === "headers" && (
          <ParamListEditor
            params={draft.headers}
            onChange={updateHeaders}
            kindLabel="请求头"
            emptyText="暂无请求头"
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
                <option value="raw">原始文本（JSON / 文本）</option>
                <option value="url_encoded">urlencoded 表单</option>
                <option value="multipart">multipart 表单（含文件）</option>
              </select>
            </label>
            {draft.body.type === "raw" && (
              <>
                <label className="field">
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
                <label className="field">
                  <span>请求体内容</span>
                  <textarea
                    className="code-textarea"
                    aria-label="请求体内容"
                    rows={8}
                    spellCheck={false}
                    value={draft.body.text}
                    placeholder={'{"key": "{{value}}"}'}
                    onChange={(event) =>
                      updateBody({
                        type: "raw",
                        content_type:
                          draft.body.type === "raw" ? draft.body.content_type : "application/json",
                        text: event.target.value,
                      })
                    }
                  />
                </label>
                <div className="button-row">
                  <button
                    type="button"
                    className="secondary-button small"
                    onClick={formatBody}
                    disabled={!draft.body.text.trim()}
                  >
                    格式化 JSON
                  </button>
                  {jsonError && (
                    <span role="alert" className="hint">
                      当前文本不是有效的 JSON，已保留原文。未加引号的变量可在发送时解析。
                    </span>
                  )}
                </div>
              </>
            )}
            {draft.body.type === "url_encoded" && (
              <ParamListEditor
                params={draft.body.params}
                onChange={(params) => updateBody({ type: "url_encoded", params })}
                kindLabel="表单参数"
                emptyText="暂无表单字段"
              />
            )}
            {draft.body.type === "multipart" && (
              <MultipartEditor
                parts={draft.body.parts}
                onPickFile={onPickFile}
                onChange={(parts) => updateBody({ type: "multipart", parts })}
              />
            )}
          </div>
        )}
        {tab === "auth" && (
          <AuthEditor
            auth={draft.auth}
            onChange={(auth) => patch({ auth })}
            effective={effectiveAuthValue}
            inheritLabel={inheritLabel}
          />
        )}
        {tab === "scripts" && (
          <ScriptsEditor scripts={draft.scripts} onChange={(scripts) => patch({ scripts })} />
        )}
        {tab === "settings" && (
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
            <span>留空使用工作区设置，0 表示不限制时长。保存后批量运行和 CLI 也会使用该值。</span>
          </label>
        )}
      </div>
    </section>
  );
}
