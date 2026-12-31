import { useEffect, useState } from "react";

import type { Backend } from "../backend";
import { errorKindLabel, normalizeError } from "../lib";
import type {
  Collection,
  Environment,
  ExportPayload,
  ImportResultDto,
  KitepostError,
} from "../types";

interface ImportExportDialogProps {
  open: boolean;
  onClose: () => void;
  backend: Backend;
  collections: Collection[];
  environments: Environment[];
  selectedCollectionId?: string | null;
  selectedEnvironmentId?: string | null;
  onWorkspaceChanged: () => Promise<void>;
}

const JSON_FILTERS = [{ name: "JSON", extensions: ["json"] }];

export function ImportExportDialog({
  open,
  onClose,
  backend,
  collections,
  environments,
  selectedCollectionId,
  selectedEnvironmentId,
  onWorkspaceChanged,
}: ImportExportDialogProps) {
  const [postmanText, setPostmanText] = useState("");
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
    if (!open) {
      return;
    }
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
  }, [open, collections, environments, selectedCollectionId, selectedEnvironmentId]);

  if (!open) {
    return null;
  }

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

  const runExport = async (
    action: () => Promise<ExportPayload>,
  ) => {
    if (busy) {
      return;
    }
    setBusy(true);
    setExportError(null);
    setExportMessage("");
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
    if (!exportPayload) {
      return;
    }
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
      const message = `已导出到 ${written}`;
      setExportMessage(message);
      if (typeof navigator !== "undefined" && navigator.clipboard) {
        // best-effort only, not required
      }
    } catch (error) {
      setExportError(normalizeError(error));
    }
  };

  return (
    <div className="modal-backdrop" role="dialog" aria-modal="true" aria-label="导入导出">
      <div className="modal-card wide">
        <div className="modal-header">
          <h2>导入 / 导出</h2>
          <button type="button" className="link-button" onClick={onClose}>
            关闭
          </button>
        </div>

        <div className="modal-body two-column">
          <section className="modal-section">
            <h3>导入 Postman 集合 / 环境</h3>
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
                onClick={() =>
                  void runImport(() => backend.importPostmanText(postmanText))
                }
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
                onClick={() =>
                  void runImport(() => backend.importEnvironmentText(postmanText))
                }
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
                onChange={(event) => setIncludeSecrets(event.target.checked)}
              />
              包含敏感变量明文（默认不包含，仅保留变量引用）
            </label>

            <div className="button-row">
              <select
                aria-label="导出集合"
                value={exportCollectionId}
                onChange={(event) => setExportCollectionId(event.target.value)}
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
                  void runExport(() =>
                    backend.exportCollection(exportCollectionId, includeSecrets),
                  )
                }
              >
                导出集合
              </button>
            </div>

            <div className="button-row">
              <select
                aria-label="导出环境"
                value={exportEnvironmentId}
                onChange={(event) => setExportEnvironmentId(event.target.value)}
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
                  void runExport(() =>
                    backend.exportEnvironment(exportEnvironmentId, includeSecrets),
                  )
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
      </div>
    </div>
  );
}
