import { useCallback, useEffect, useRef, useState } from "react";
import { CheckCircle2, FileUp, Upload, X } from "lucide-react";

import type { Backend } from "../backend";
import { errorKindLabel, normalizeError } from "../lib";
import type {
  DetectedImportFormat,
  DetectedImportInfo,
  ImportWarning,
  KitepostError,
  OpenApiGrouping,
} from "../types";
import { Modal } from "./Modal";
import { SelectMenu, type SelectOption } from "./ui/SelectMenu";

interface DropImportOverlayProps {
  backend: Backend;
  disabled?: boolean;
  onWorkspaceChanged: () => Promise<void>;
  onNotify?: (kind: "info" | "success" | "error", message: string) => void;
}

type PendingDropSource =
  | { kind: "path"; path: string; fileName: string }
  | { kind: "text"; fileName: string; text: string };

interface PendingDropImport {
  source: PendingDropSource;
  info: DetectedImportInfo;
}

interface DropImportSuccess {
  headline: string;
  detail?: string;
  warnings: ImportWarning[];
}

const SUPPORTED_EXTENSIONS = [".json", ".yaml", ".yml", ".har"];

function extractFileName(pathOrName: string): string {
  const parts = pathOrName.split(/[\\/]/);
  return parts[parts.length - 1] || pathOrName;
}

function pickSupportedPath(paths: string[]): string | null {
  if (!paths || paths.length === 0) return null;
  const preferred = paths.find((p) => {
    const lower = p.toLowerCase();
    return SUPPORTED_EXTENSIONS.some((ext) => lower.endsWith(ext));
  });
  return preferred ?? paths[0];
}

function hasFileTransfer(dataTransfer: DataTransfer | null | undefined): boolean {
  if (!dataTransfer) return false;
  if (dataTransfer.files && dataTransfer.files.length > 0) return true;
  if (!dataTransfer.types) return false;
  return Array.from(dataTransfer.types).includes("Files");
}

const FORMAT_OVERRIDE_OPTIONS: SelectOption<DetectedImportFormat>[] = [
  { value: "postman_collection", label: "Postman Collection v2.1" },
  { value: "postman_environment", label: "Postman Environment" },
  { value: "openapi", label: "OpenAPI / Swagger (JSON / YAML)" },
  { value: "insomnia", label: "Insomnia v4 (JSON / YAML)" },
  { value: "har", label: "HAR 1.2 (.har)" },
];

const OPENAPI_GROUPING_OPTIONS: SelectOption<OpenApiGrouping>[] = [
  { value: "tags", label: "按 OpenAPI Tags 分组（默认）" },
  { value: "path", label: "按路径层级分组" },
];

export function DropImportOverlay({
  backend,
  disabled = false,
  onWorkspaceChanged,
  onNotify,
}: DropImportOverlayProps) {
  const [dragging, setDragging] = useState(false);
  const [inspecting, setInspecting] = useState(false);
  const [pending, setPending] = useState<PendingDropImport | null>(null);
  const [selectedFormat, setSelectedFormat] = useState<DetectedImportFormat>("unknown");
  const [openApiGrouping, setOpenApiGrouping] = useState<OpenApiGrouping>("tags");
  const [harCollectionName, setHarCollectionName] = useState("");
  const [harFilterStatic, setHarFilterStatic] = useState(true);
  const [harStripBrowserHeaders, setHarStripBrowserHeaders] = useState(true);
  const [harDeduplicate, setHarDeduplicate] = useState(false);
  const [importing, setImporting] = useState(false);
  const [importError, setImportError] = useState<KitepostError | null>(null);
  const [importSuccess, setImportSuccess] = useState<DropImportSuccess | null>(null);

  const htmlDragDepthRef = useRef(0);

  const resetPending = useCallback(() => {
    setPending(null);
    setImportError(null);
    setImportSuccess(null);
    setImporting(false);
  }, []);

  const openDetectedImport = useCallback(
    (source: PendingDropSource, info: DetectedImportInfo) => {
      setPending({ source, info });
      setSelectedFormat(info.format);
      setOpenApiGrouping("tags");
      setHarCollectionName(info.name ?? "");
      setHarFilterStatic(true);
      setHarStripBrowserHeaders(true);
      setHarDeduplicate(false);
      setImportError(null);
      setImportSuccess(null);
    },
    [],
  );

  const handleDroppedFilePath = useCallback(
    async (paths: string[]) => {
      if (disabled) return;
      const target = pickSupportedPath(paths);
      if (!target) return;
      setInspecting(true);
      setImportError(null);
      try {
        const info = await backend.inspectImportFile(target);
        openDetectedImport(
          { kind: "path", path: target, fileName: extractFileName(target) },
          info,
        );
      } catch (err) {
        const normalized = normalizeError(err);
        onNotify?.("error", `无法识别拖入文件：${normalized.message}`);
      } finally {
        setInspecting(false);
      }
    },
    [backend, disabled, onNotify, openDetectedImport],
  );

  const handleDroppedHtmlFile = useCallback(
    async (file: File) => {
      if (disabled) return;
      setInspecting(true);
      setImportError(null);
      try {
        const text =
          typeof file.text === "function"
            ? await file.text()
            : await new Response(file).text();
        const info = await backend.detectImportText(file.name, text);
        openDetectedImport({ kind: "text", fileName: file.name, text }, info);
      } catch (err) {
        const normalized = normalizeError(err);
        onNotify?.("error", `无法读取拖入文件：${normalized.message}`);
      } finally {
        setInspecting(false);
      }
    },
    [backend, disabled, onNotify, openDetectedImport],
  );

  // Subscribe to Tauri native window drag-drop events.
  useEffect(() => {
    if (disabled) return;
    let disposed = false;
    const unlisteners: Array<() => void> = [];

    const register = async () => {
      const entries: Array<Promise<() => void>> = [
        backend.listen("file_drag_enter", () => {
          if (!disposed) setDragging(true);
        }),
        backend.listen("file_drag_leave", () => {
          if (!disposed) setDragging(false);
        }),
        backend.listen("file_drop", (payload) => {
          if (disposed) return;
          setDragging(false);
          void handleDroppedFilePath(payload.paths ?? []);
        }),
      ];
      const settled = await Promise.allSettled(entries);
      for (const item of settled) {
        if (item.status === "fulfilled") {
          if (disposed) item.value();
          else unlisteners.push(item.value);
        }
      }
    };

    void register();
    return () => {
      disposed = true;
      for (const fn of unlisteners) fn();
    };
  }, [backend, disabled, handleDroppedFilePath]);

  // Also support HTML5 drag-and-drop for browser/WebView file drops.
  useEffect(() => {
    if (disabled) return;

    const onDragEnter = (event: DragEvent) => {
      if (!hasFileTransfer(event.dataTransfer)) return;
      event.preventDefault();
      htmlDragDepthRef.current += 1;
      setDragging(true);
    };

    const onDragOver = (event: DragEvent) => {
      if (!hasFileTransfer(event.dataTransfer)) return;
      event.preventDefault();
      if (event.dataTransfer) {
        event.dataTransfer.dropEffect = "copy";
      }
    };

    const onDragLeave = (event: DragEvent) => {
      if (!hasFileTransfer(event.dataTransfer)) return;
      htmlDragDepthRef.current = Math.max(0, htmlDragDepthRef.current - 1);
      if (htmlDragDepthRef.current === 0) {
        setDragging(false);
      }
    };

    const onDrop = (event: DragEvent) => {
      if (!hasFileTransfer(event.dataTransfer)) return;
      event.preventDefault();
      htmlDragDepthRef.current = 0;
      setDragging(false);
      const files = event.dataTransfer?.files;
      if (files && files.length > 0) {
        const preferred =
          Array.from(files).find((f) =>
            SUPPORTED_EXTENSIONS.some((ext) => f.name.toLowerCase().endsWith(ext)),
          ) ?? files[0];
        void handleDroppedHtmlFile(preferred);
      }
    };

    window.addEventListener("dragenter", onDragEnter);
    window.addEventListener("dragover", onDragOver);
    window.addEventListener("dragleave", onDragLeave);
    window.addEventListener("drop", onDrop);
    return () => {
      window.removeEventListener("dragenter", onDragEnter);
      window.removeEventListener("dragover", onDragOver);
      window.removeEventListener("dragleave", onDragLeave);
      window.removeEventListener("drop", onDrop);
    };
  }, [disabled, handleDroppedHtmlFile]);

  const handleConfirmImport = async () => {
    if (!pending || importing || selectedFormat === "unknown") return;
    setImporting(true);
    setImportError(null);
    try {
      const { source } = pending;
      if (selectedFormat === "postman_collection") {
        const res =
          source.kind === "path"
            ? await backend.importPostmanFile(source.path)
            : await backend.importPostmanText(source.text);
        setImportSuccess({
          headline: `集合「${res.collection?.name ?? ""}」`,
          warnings: res.warnings,
        });
      } else if (selectedFormat === "postman_environment") {
        const res =
          source.kind === "path"
            ? await backend.importEnvironmentFile(source.path)
            : await backend.importEnvironmentText(source.text);
        setImportSuccess({
          headline: `环境「${res.environment?.name ?? ""}」`,
          warnings: res.warnings,
        });
      } else if (selectedFormat === "openapi") {
        const res =
          source.kind === "path"
            ? await backend.importOpenApiFile(source.path, openApiGrouping)
            : await backend.importOpenApiText(source.text, openApiGrouping);
        setImportSuccess({
          headline: `OpenAPI 集合「${res.collection?.name ?? ""}」`,
          warnings: res.warnings,
        });
      } else if (selectedFormat === "insomnia") {
        const res =
          source.kind === "path"
            ? await backend.importInsomniaFile(source.path)
            : await backend.importInsomniaText(source.text);
        const parts: string[] = [];
        if (res.collections.length > 0) {
          parts.push(`${res.collections.length} 个集合`);
        }
        if (res.environments.length > 0) {
          parts.push(`${res.environments.length} 个环境`);
        }
        setImportSuccess({
          headline: `Insomnia（${parts.join("，") || "导入完成"}）`,
          warnings: res.warnings,
        });
      } else if (selectedFormat === "har") {
        const options = {
          collection_name: harCollectionName.trim() || null,
          filter_static_assets: harFilterStatic,
          strip_browser_headers: harStripBrowserHeaders,
          deduplicate: harDeduplicate,
        };
        const res =
          source.kind === "path"
            ? await backend.importHarFile(source.path, options)
            : await backend.importHarText(source.text, options);
        setImportSuccess({
          headline: `HAR 集合「${res.collection.name}」`,
          detail: `已导入 ${res.imported_entries} / ${res.total_entries} 条请求（跳过静态资源 ${res.skipped_static_assets} 条，去重 ${res.skipped_duplicates} 条）。`,
          warnings: res.warnings,
        });
      }
      await onWorkspaceChanged();
      onNotify?.("success", `已通过拖拽导入：${pending.source.fileName}`);
    } catch (err) {
      setImportError(normalizeError(err));
    } finally {
      setImporting(false);
    }
  };

  return (
    <>
      {(dragging || inspecting) && (
        <div
          className="drop-import-overlay"
          data-testid="drop-import-overlay"
          role="status"
          aria-live="polite"
        >
          <div className="drop-import-card">
            <div className="drop-import-icon">
              <FileUp size={32} strokeWidth={1.65} aria-hidden="true" />
            </div>
            <h3>{inspecting ? "正在识别文件格式…" : "释放文件以自动识别并导入"}</h3>
            <p className="hint">
              支持 Postman（JSON）、OpenAPI / Swagger（JSON / YAML）、Insomnia v4 与 HAR 1.2（.har）
            </p>
          </div>
        </div>
      )}

      {pending && (
        <Modal label="拖拽文件导入确认" className="drop-import-confirm-modal" onClose={resetPending}>
          <div className="modal-header">
            <div className="modal-title-with-icon">
              <Upload size={16} strokeWidth={1.85} aria-hidden="true" />
              <h2>拖拽文件导入确认</h2>
            </div>
            <button type="button" className="secondary-button small" onClick={resetPending}>
              <X size={13} strokeWidth={1.9} aria-hidden="true" />
              关闭
            </button>
          </div>

          <div className="modal-body">
            <div className="drop-detected-summary" data-testid="drop-detected-summary">
              <div className="drop-detected-row">
                <span className="hint">文件</span>
                <code>{pending.source.fileName}</code>
              </div>
              <div className="drop-detected-row">
                <span className="hint">识别格式</span>
                <span
                  className={`badge ${pending.info.format === "unknown" ? "warn" : "ok"}`}
                  data-testid="drop-detected-format"
                >
                  {pending.info.label}
                </span>
              </div>
              {pending.info.name && (
                <div className="drop-detected-row">
                  <span className="hint">名称</span>
                  <strong>{pending.info.name}</strong>
                </div>
              )}
              {pending.info.item_count !== undefined && pending.info.item_count !== null && (
                <div className="drop-detected-row">
                  <span className="hint">预估条目</span>
                  <span>{pending.info.item_count} 项</span>
                </div>
              )}
              {pending.info.detail && <p className="hint">{pending.info.detail}</p>}
            </div>

            {!importSuccess && (
              <>
                <div className="field">
                  <span>导入格式</span>
                  <SelectMenu
                    ariaLabel="拖拽导入格式"
                    value={selectedFormat === "unknown" ? "" : selectedFormat}
                    placeholder="请选择要按何种格式导入…"
                    options={FORMAT_OVERRIDE_OPTIONS}
                    onChange={(next) => setSelectedFormat(next as DetectedImportFormat)}
                  />
                </div>

                {selectedFormat === "openapi" && (
                  <div className="field">
                    <span>OpenAPI 分组方式</span>
                    <SelectMenu
                      ariaLabel="拖拽 OpenAPI 分组方式"
                      value={openApiGrouping}
                      options={OPENAPI_GROUPING_OPTIONS}
                      onChange={setOpenApiGrouping}
                    />
                  </div>
                )}

                {selectedFormat === "har" && (
                  <div className="har-options-box">
                    <label className="field">
                      <span>集合名称（可选）</span>
                      <input
                        type="text"
                        aria-label="拖拽 HAR 集合名称"
                        value={harCollectionName}
                        onChange={(event) => setHarCollectionName(event.target.value)}
                      />
                    </label>
                    <label className="checkbox-field">
                      <input
                        type="checkbox"
                        checked={harFilterStatic}
                        onChange={(event) => setHarFilterStatic(event.target.checked)}
                      />
                      过滤图片/字体/CSS/JS 等静态资源
                    </label>
                    <label className="checkbox-field">
                      <input
                        type="checkbox"
                        checked={harStripBrowserHeaders}
                        onChange={(event) => setHarStripBrowserHeaders(event.target.checked)}
                      />
                      剔除浏览器噪声头并将鉴权头自动标记为敏感
                    </label>
                    <label className="checkbox-field">
                      <input
                        type="checkbox"
                        checked={harDeduplicate}
                        onChange={(event) => setHarDeduplicate(event.target.checked)}
                      />
                      按方法与 URL 去重
                    </label>
                  </div>
                )}
              </>
            )}

            {importError && (
              <div className="banner error" role="alert" data-testid="drop-import-error">
                <strong>{errorKindLabel(importError)}</strong>
                <p>{importError.message}</p>
              </div>
            )}

            {importSuccess && (
              <div className="banner success" role="status" data-testid="drop-import-success">
                <strong>
                  <CheckCircle2 size={14} strokeWidth={2} aria-hidden="true" /> 导入成功：
                  {importSuccess.headline}
                </strong>
                {importSuccess.detail && <p>{importSuccess.detail}</p>}
                {importSuccess.warnings.length > 0 && (
                  <ul>
                    {importSuccess.warnings.map((w, idx) => (
                      <li key={idx}>
                        <code>{w.path}</code>：{w.reason}
                      </li>
                    ))}
                  </ul>
                )}
              </div>
            )}

            <div className="modal-footer-actions">
              <button type="button" className="secondary-button small" onClick={resetPending}>
                {importSuccess ? "完成" : "取消"}
              </button>
              {!importSuccess && (
                <button
                  type="button"
                  className="primary-button small"
                  disabled={importing || selectedFormat === "unknown"}
                  onClick={() => void handleConfirmImport()}
                >
                  {importing ? "正在导入…" : "确认导入"}
                </button>
              )}
            </div>
          </div>
        </Modal>
      )}
    </>
  );
}
