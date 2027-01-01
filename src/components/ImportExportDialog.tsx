import { useEffect, useState } from "react";

import type { Backend } from "../backend";
import { errorKindLabel, normalizeError } from "../lib";
import type {
  Collection,
  Environment,
  ExportPayload,
  ImportResultDto,
  KitepostError,
  OpenApiGrouping,
} from "../types";
import { Modal } from "./Modal";

interface ImportExportDialogProps {
  onClose: () => void;
  backend: Backend;
  collections: Collection[];
  environments: Environment[];
  selectedCollectionId?: string | null;
  selectedEnvironmentId?: string | null;
  onWorkspaceChanged: () => Promise<void>;
}

const JSON_FILTERS = [{ name: "JSON", extensions: ["json"] }];
const OPENAPI_FILTERS = [{ name: "OpenAPI / Swagger (JSON / YAML)", extensions: ["json", "yaml", "yml"] }];

type ImportTab = "postman" | "openapi";

export function ImportExportDialog({
  onClose,
  backend,
  collections,
  environments,
  selectedCollectionId,
  selectedEnvironmentId,
  onWorkspaceChanged,
}: ImportExportDialogProps) {
  const [importTab, setImportTab] = useState<ImportTab>("postman");
  const [postmanText, setPostmanText] = useState("");
  const [openApiText, setOpenApiText] = useState("");
  const [openApiGrouping, setOpenApiGrouping] = useState<OpenApiGrouping>("tags");
  const [importResult, setImportResult] = useState<ImportResultDto | null>(null);
  const [importError, setImportError] = useState<KitepostError | null>(null);
  const [includeSecrets, setIncludeSecrets] = useState(false);
  const [exportCollectionId, setExportCollectionId] = useState("");
  const [exportEnvironmentId, setExportEnvironmentId] = useState("");
  const [exportPayload, setExportPayload] = useState<ExportPayload | null>(null);
  const [exportError, setExportError] = useState<KitepostError | null>(null);
  const [exportMessage, setExportMessage] = useState("");
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    setExportCollectionId((current) => {
      if (current && collections.some((collection) => collection.id === current)) {
        return current;
      }
      return selectedCollectionId ?? collections[0]?.id ?? "";
    });
    setExportEnvironmentId((current) => {
      if (current && environments.some((environment) => environment.id === current)) {
        return current;
      }
      return selectedEnvironmentId ?? environments[0]?.id ?? "";
    });
  }, [collections, environments, selectedCollectionId, selectedEnvironmentId]);

  const handleImportResult = async (result: ImportResultDto) => {
    setImportResult(result);
    setImportError(null);
    await onWorkspaceChanged();
  };

  const runImport = async (action: () => Promise<ImportResultDto>) => {
    if (busy) {
      return;
    }
    setBusy(true);
    setImportError(null);
    try {
      await handleImportResult(await action());
    } catch (error) {
      setImportResult(null);
      setImportError(normalizeError(error));
    } finally {
      setBusy(false);
    }
  };

  const importPostmanFile = async () => {
    try {
      const path = await backend.pickOpenFile({
        title: "选择 Postman 集合或环境 JSON",
        filters: JSON_FILTERS,
      });
      if (path) {
        await runImport(() => backend.importPostmanFile(path));
      }
    } catch (error) {
      setImportResult(null);
      setImportError(normalizeError(error));
    }
  };

  const importEnvironmentFile = async () => {
    try {
      const path = await backend.pickOpenFile({
        title: "选择 Postman 环境 JSON",
        filters: JSON_FILTERS,
      });
      if (path) {
        await runImport(() => backend.importEnvironmentFile(path));
      }
    } catch (error) {
      setImportResult(null);
      setImportError(normalizeError(error));
    }
  };

  const importOpenApiFile = async () => {
    try {
      const path = await backend.pickOpenFile({
        title: "选择 OpenAPI 3.x / Swagger 2.0 文件（JSON 或 YAML）",
        filters: OPENAPI_FILTERS,
      });
      if (path) {
        await runImport(() => backend.importOpenApiFile(path, openApiGrouping));
      }
    } catch (error) {
      setImportResult(null);
      setImportError(normalizeError(error));
    }
  };

  const clearPreview = () => {
    setExportPayload(null);
    setExportMessage("");
    setExportError(null);
  };

  const runExport = async (action: () => Promise<ExportPayload>) => {
    if (busy) {
      return;
    }
    setBusy(true);
    clearPreview();
    try {
      const payload = await action();
      setExportPayload(payload);
    } catch (error) {
      setExportPayload(null);
      setExportError(normalizeError(error));
    } finally {
      setBusy(false);
    }
  };

  const saveExportFile = async () => {
    if (!exportPayload || busy) {
      return;
    }
    setBusy(true);
    try {
      const path = await backend.pickSaveFile({
        title: "保存导出文件",
        default_file_name: exportPayload.file_name,
        filters: JSON_FILTERS,
      });
      if (!path) {
        return;
      }
      const written = await backend.writeTextFile(path, exportPayload.content);
      setExportMessage(`已导出到 ${written}`);
    } catch (error) {
      setExportError(normalizeError(error));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal label="导入导出" onClose={onClose} className="wide">
      <div className="modal-header">
        <h2>导入 / 导出</h2>
        <button type="button" className="link-button" onClick={onClose}>
          关闭
        </button>
      </div>

      <div className="modal-body two-column">
        <section className="modal-section">
          <h3>导入集合 / 环境</h3>
          <div className="subtabs" role="tablist" aria-label="导入格式">
            <button
              type="button"
              role="tab"
              aria-selected={importTab === "postman"}
              className={`subtab${importTab === "postman" ? " active" : ""}`}
              onClick={() => {
                setImportTab("postman");
                setImportError(null);
              }}
            >
              Postman / 环境
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={importTab === "openapi"}
              className={`subtab${importTab === "openapi" ? " active" : ""}`}
              onClick={() => {
                setImportTab("openapi");
                setImportError(null);
              }}
            >
              OpenAPI / Swagger
            </button>
          </div>

          {importTab === "postman" && (
            <>
              <textarea
                className="code-textarea"
                aria-label="Postman JSON 文本"
                rows={6}
                spellCheck={false}
                placeholder="粘贴 Collection v2.1 或环境 JSON"
                value={postmanText}
                onChange={(event) => setPostmanText(event.target.value)}
              />
              <div className="button-row">
                <button
                  type="button"
                  className="primary-button small"
                  disabled={busy || !postmanText.trim()}
                  onClick={() => void runImport(() => backend.importPostmanText(postmanText))}
                >
                  导入 Postman 文本
                </button>
                <button
                  type="button"
                  className="secondary-button small"
                  disabled={busy}
                  onClick={() => void importPostmanFile()}
                >
                  从文件导入 Postman
                </button>
                <button
                  type="button"
                  className="secondary-button small"
                  disabled={busy || !postmanText.trim()}
                  onClick={() => void runImport(() => backend.importEnvironmentText(postmanText))}
                >
                  导入环境文本
                </button>
                <button
                  type="button"
                  className="secondary-button small"
                  disabled={busy}
                  onClick={() => void importEnvironmentFile()}
                >
                  从文件导入环境
                </button>
              </div>
            </>
          )}

          {importTab === "openapi" && (
            <>
              <label className="field">
                <span>分组方式</span>
                <select
                  aria-label="OpenAPI 分组方式"
                  value={openApiGrouping}
                  disabled={busy}
                  onChange={(event) => setOpenApiGrouping(event.target.value as OpenApiGrouping)}
                >
                  <option value="tags">按 OpenAPI Tags 分组（默认）</option>
                  <option value="path">按路径层级分组</option>
                </select>
              </label>
              <textarea
                className="code-textarea"
                aria-label="OpenAPI 文档文本"
                rows={6}
                spellCheck={false}
                placeholder="粘贴 OpenAPI 3.0 / 3.1 或 Swagger 2.0 文档（JSON 或 YAML）"
                value={openApiText}
                onChange={(event) => setOpenApiText(event.target.value)}
              />
              <p className="hint">
                仅在本地解析 JSON / YAML，不发起任何远程 $ref 或网络拉取；自动提取 baseUrl、参数、示例 JSON 与常见鉴权。
              </p>
              <div className="button-row">
                <button
                  type="button"
                  className="primary-button small"
                  disabled={busy || !openApiText.trim()}
                  onClick={() =>
                    void runImport(() => backend.importOpenApiText(openApiText, openApiGrouping))
                  }
                >
                  导入 OpenAPI 文本
                </button>
                <button
                  type="button"
                  className="secondary-button small"
                  disabled={busy}
                  onClick={() => void importOpenApiFile()}
                >
                  从文件导入 OpenAPI
                </button>
              </div>
            </>
          )}

          {importError && (
            <div className="banner error" role="alert" data-testid="import-error">
              <strong>{errorKindLabel(importError)}</strong>
              <p>{importError.message}</p>
            </div>
          )}

          {importResult && (
            <div className="banner success" role="status" data-testid="import-success">
              <strong>
                导入成功：
                {importResult.kind === "collection"
                  ? `集合「${importResult.collection?.name ?? ""}」`
                  : `环境「${importResult.environment?.name ?? ""}」`}
              </strong>
              {importResult.warnings.length > 0 ? (
                <div data-testid="import-warnings">
                  <p>以下字段无法转换（共 {importResult.warnings.length} 项）：</p>
                  <ul>
                    {importResult.warnings.map((warning, index) => (
                      <li key={index}>
                        <code>{warning.path}</code>：{warning.reason}
                      </li>
                    ))}
                  </ul>
                </div>
              ) : (
                <p>没有警告。</p>
              )}
            </div>
          )}
        </section>

        <section className="modal-section">
          <h3>导出</h3>
          <label className="checkbox-field">
            <input
              type="checkbox"
              aria-label="导出包含敏感明文"
              checked={includeSecrets}
              disabled={busy}
              onChange={(event) => {
                clearPreview();
                setIncludeSecrets(event.target.checked);
              }}
            />
            包含敏感变量明文（默认不包含，仅保留变量引用）
          </label>

          <div className="button-row">
            <select
              aria-label="导出集合"
              value={exportCollectionId}
              disabled={busy}
              onChange={(event) => {
                clearPreview();
                setIncludeSecrets(false);
                setExportCollectionId(event.target.value);
              }}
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
              className="secondary-button small"
              disabled={busy || !exportCollectionId}
              onClick={() =>
                void runExport(() => backend.exportCollection(exportCollectionId, includeSecrets))
              }
            >
              导出集合
            </button>
          </div>

          <div className="button-row">
            <select
              aria-label="导出环境"
              value={exportEnvironmentId}
              disabled={busy}
              onChange={(event) => {
                clearPreview();
                setIncludeSecrets(false);
                setExportEnvironmentId(event.target.value);
              }}
            >
              {environments.length === 0 && <option value="">暂无环境</option>}
              {environments.map((environment) => (
                <option key={environment.id} value={environment.id}>
                  {environment.name}
                </option>
              ))}
            </select>
            <button
              type="button"
              className="secondary-button small"
              disabled={busy || !exportEnvironmentId}
              onClick={() =>
                void runExport(() => backend.exportEnvironment(exportEnvironmentId, includeSecrets))
              }
            >
              导出环境
            </button>
          </div>

          {exportError && (
            <div className="banner error" role="alert" data-testid="export-error">
              <strong>{errorKindLabel(exportError)}</strong>
              <p>{exportError.message}</p>
            </div>
          )}

          {exportPayload && (
            <div className="export-preview" data-testid="export-preview">
              <p className="hint">
                文件：{exportPayload.file_name}（
                {exportPayload.include_secrets ? "包含敏感明文" : "已脱敏，不含敏感明文"}）
              </p>
              <textarea
                className="code-textarea"
                aria-label="导出内容"
                rows={8}
                readOnly
                value={exportPayload.content}
              />
              <button
                type="button"
                className="primary-button small"
                disabled={busy}
                onClick={() => void saveExportFile()}
              >
                保存导出文件
              </button>
            </div>
          )}
          {exportMessage && (
            <p className="hint" role="status">
              {exportMessage}
            </p>
          )}
        </section>
      </div>
    </Modal>
  );
}
