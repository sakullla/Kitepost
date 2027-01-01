import { Fragment, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import {
  ArrowDownUp,
  Check,
  Copy,
  Download,
  Eye,
  FileCode2,
  FileText,
  Upload,
  X,
} from "lucide-react";

import type { Backend } from "../backend";
import { collectFolderOptions, errorKindLabel, normalizeError } from "../lib";
import type {
  Collection,
  Environment,
  ExportPayload,
  HarImportResultDto,
  ImportResultDto,
  ImportWarning,
  InsomniaImportResultDto,
  KitepostError,
  OpenApiGrouping,
} from "../types";
import {
  parseMarkdown,
  type MarkdownBlock,
  type MarkdownInline,
} from "../utils/markdown";
import { Modal } from "./Modal";
import { SelectMenu, type SelectOption } from "./ui/SelectMenu";

interface ImportExportDialogProps {
  onClose: () => void;
  backend: Backend;
  collections: Collection[];
  environments: Environment[];
  selectedCollectionId?: string | null;
  selectedFolderId?: string | null;
  autoExportMarkdown?: boolean;
  selectedEnvironmentId?: string | null;
  onWorkspaceChanged: () => Promise<void>;
}

const JSON_FILTERS = [{ name: "JSON", extensions: ["json"] }];
const OPENAPI_FILTERS = [
  { name: "OpenAPI / Swagger (JSON / YAML)", extensions: ["json", "yaml", "yml"] },
];
const INSOMNIA_FILTERS = [
  { name: "Insomnia v4 (JSON / YAML)", extensions: ["json", "yaml", "yml"] },
];
const HAR_FILTERS = [{ name: "HAR 1.2 (.har / .json)", extensions: ["har", "json"] }];
const MARKDOWN_FILTERS = [{ name: "Markdown 文档", extensions: ["md", "markdown"] }];

type ImportTab = "postman" | "openapi" | "insomnia" | "har";

interface UnifiedImportSummary {
  headline: string;
  detail?: string;
  warnings: ImportWarning[];
}

function renderMdInline(nodes: MarkdownInline[], keyPrefix: string): ReactNode[] {
  return nodes.map((node, idx) => {
    const key = `${keyPrefix}-${idx}`;
    switch (node.type) {
      case "text":
        return <Fragment key={key}>{node.text}</Fragment>;
      case "code":
        return (
          <code key={key} className="md-inline-code">
            {node.text}
          </code>
        );
      case "strong":
        return <strong key={key}>{renderMdInline(node.children, key)}</strong>;
      case "em":
        return <em key={key}>{renderMdInline(node.children, key)}</em>;
      case "del":
        return <del key={key}>{renderMdInline(node.children, key)}</del>;
      case "link":
        return (
          <a
            key={key}
            href={node.href}
            target="_blank"
            rel="noopener noreferrer"
            className="md-link"
          >
            {renderMdInline(node.children, key)}
          </a>
        );
    }
  });
}

function renderMdBlocks(blocks: MarkdownBlock[], keyPrefix: string): ReactNode[] {
  return blocks.map((block, idx) => {
    const key = `${keyPrefix}-b${idx}`;
    switch (block.type) {
      case "heading": {
        const content = renderMdInline(block.children, key);
        if (block.level === 1) return <h1 key={key}>{content}</h1>;
        if (block.level === 2) return <h2 key={key}>{content}</h2>;
        if (block.level === 3) return <h3 key={key}>{content}</h3>;
        if (block.level === 4) return <h4 key={key}>{content}</h4>;
        if (block.level === 5) return <h5 key={key}>{content}</h5>;
        return <h6 key={key}>{content}</h6>;
      }
      case "paragraph":
        return (
          <p key={key}>
            {block.lines.map((line, lIdx) => (
              <Fragment key={`${key}-l${lIdx}`}>
                {lIdx > 0 && <br />}
                {renderMdInline(line, `${key}-l${lIdx}`)}
              </Fragment>
            ))}
          </p>
        );
      case "code":
        return (
          <pre key={key} className="md-code-block">
            <code>{block.code}</code>
          </pre>
        );
      case "blockquote":
        return <blockquote key={key}>{renderMdBlocks(block.blocks, key)}</blockquote>;
      case "list": {
        const ListTag = block.ordered ? "ol" : "ul";
        return (
          <ListTag key={key}>
            {block.items.map((item, iIdx) => (
              <li key={`${key}-li${iIdx}`}>{renderMdInline(item, `${key}-li${iIdx}`)}</li>
            ))}
          </ListTag>
        );
      }
      case "table":
        return (
          <div key={key} className="md-table-wrap">
            <table className="md-table">
              <thead>
                <tr>
                  {block.headers.map((header, hIdx) => (
                    <th key={`${key}-th${hIdx}`}>{renderMdInline(header, `${key}-th${hIdx}`)}</th>
                  ))}
                </tr>
              </thead>
              <tbody>
                {block.rows.map((row, rIdx) => (
                  <tr key={`${key}-tr${rIdx}`}>
                    {row.map((cell, cIdx) => (
                      <td key={`${key}-td${rIdx}-${cIdx}`}>
                        {renderMdInline(cell, `${key}-td${rIdx}-${cIdx}`)}
                      </td>
                    ))}
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        );
      case "hr":
        return <hr key={key} />;
    }
  });
}

export function ImportExportDialog({
  onClose,
  backend,
  collections,
  environments,
  selectedCollectionId,
  selectedFolderId = null,
  autoExportMarkdown = false,
  selectedEnvironmentId,
  onWorkspaceChanged,
}: ImportExportDialogProps) {
  const [importTab, setImportTab] = useState<ImportTab>("postman");
  const [postmanText, setPostmanText] = useState("");
  const [openApiText, setOpenApiText] = useState("");
  const [openApiGrouping, setOpenApiGrouping] = useState<OpenApiGrouping>("tags");
  const [insomniaText, setInsomniaText] = useState("");
  const [harText, setHarText] = useState("");
  const [harCollectionName, setHarCollectionName] = useState("");
  const [harFilterStatic, setHarFilterStatic] = useState(true);
  const [harStripBrowserHeaders, setHarStripBrowserHeaders] = useState(true);
  const [harDeduplicate, setHarDeduplicate] = useState(false);

  const [importSummary, setImportSummary] = useState<UnifiedImportSummary | null>(null);
  const [importError, setImportError] = useState<KitepostError | null>(null);

  const [includeSecrets, setIncludeSecrets] = useState(false);
  const [exportCollectionId, setExportCollectionId] = useState(() => {
    if (selectedCollectionId && collections.some((c) => c.id === selectedCollectionId)) {
      return selectedCollectionId;
    }
    return collections[0]?.id ?? "";
  });
  const [exportEnvironmentId, setExportEnvironmentId] = useState(() => {
    if (selectedEnvironmentId && environments.some((e) => e.id === selectedEnvironmentId)) {
      return selectedEnvironmentId;
    }
    return environments[0]?.id ?? "";
  });
  const [mdFolderId, setMdFolderId] = useState(() => selectedFolderId ?? "");
  const [mdIncludeToc, setMdIncludeToc] = useState(true);
  const [mdIncludeCurl, setMdIncludeCurl] = useState(true);
  const [mdIncludeDisabled, setMdIncludeDisabled] = useState(false);
  const [exportPayload, setExportPayload] = useState<ExportPayload | null>(null);
  const [exportKind, setExportKind] = useState<"json" | "markdown">("json");
  const [exportPreviewMode, setExportPreviewMode] = useState<"source" | "preview">("source");
  const [exportError, setExportError] = useState<KitepostError | null>(null);
  const [exportMessage, setExportMessage] = useState("");
  const [copiedExport, setCopiedExport] = useState(false);
  const [busy, setBusy] = useState(false);
  const autoExportTriggeredRef = useRef(false);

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

  const selectedExportCollection = useMemo(
    () => collections.find((c) => c.id === exportCollectionId) ?? null,
    [collections, exportCollectionId],
  );

  const exportFolderOptions = useMemo<SelectOption[]>(() => {
    const base: SelectOption[] = [{ value: "", label: "整个集合" }];
    if (!selectedExportCollection) return base;
    for (const opt of collectFolderOptions(selectedExportCollection)) {
      base.push({ value: opt.folder.id, label: opt.path });
    }
    return base;
  }, [selectedExportCollection]);

  useEffect(() => {
    if (mdFolderId && !exportFolderOptions.some((o) => o.value === mdFolderId)) {
      setMdFolderId("");
    }
  }, [exportFolderOptions, mdFolderId]);

  const openApiGroupingOptions: SelectOption<OpenApiGrouping>[] = [
    { value: "tags", label: "按 OpenAPI Tags 分组（默认）" },
    { value: "path", label: "按路径层级分组" },
  ];

  const collectionOptions: SelectOption[] =
    collections.length === 0
      ? [{ value: "", label: "暂无集合", disabled: true }]
      : collections.map((c) => ({ value: c.id, label: c.name }));

  const environmentOptions: SelectOption[] =
    environments.length === 0
      ? [{ value: "", label: "暂无环境", disabled: true }]
      : environments.map((e) => ({ value: e.id, label: e.name }));

  const runStandardImport = async (action: () => Promise<ImportResultDto>) => {
    if (busy) return;
    setBusy(true);
    setImportError(null);
    try {
      const result = await action();
      setImportSummary({
        headline:
          result.kind === "collection"
            ? `集合「${result.collection?.name ?? ""}」`
            : `环境「${result.environment?.name ?? ""}」`,
        warnings: result.warnings,
      });
      await onWorkspaceChanged();
    } catch (error) {
      setImportSummary(null);
      setImportError(normalizeError(error));
    } finally {
      setBusy(false);
    }
  };

  const runInsomniaImport = async (action: () => Promise<InsomniaImportResultDto>) => {
    if (busy) return;
    setBusy(true);
    setImportError(null);
    try {
      const result = await action();
      const parts: string[] = [];
      if (result.collections.length > 0) {
        parts.push(
          `${result.collections.length} 个集合（${result.collections.map((c) => c.name).join("、")}）`,
        );
      }
      if (result.environments.length > 0) {
        parts.push(
          `${result.environments.length} 个环境（${result.environments.map((e) => e.name).join("、")}）`,
        );
      }
      setImportSummary({
        headline: parts.length > 0 ? `Insomnia：${parts.join("，")}` : "Insomnia 工作区",
        warnings: result.warnings,
      });
      await onWorkspaceChanged();
    } catch (error) {
      setImportSummary(null);
      setImportError(normalizeError(error));
    } finally {
      setBusy(false);
    }
  };

  const runHarImport = async (action: () => Promise<HarImportResultDto>) => {
    if (busy) return;
    setBusy(true);
    setImportError(null);
    try {
      const result = await action();
      setImportSummary({
        headline: `HAR 集合「${result.collection.name}」`,
        detail: `已导入 ${result.imported_entries} / ${result.total_entries} 条请求（跳过静态资源 ${result.skipped_static_assets} 条，去重 ${result.skipped_duplicates} 条）；敏感鉴权头已自动标记为 secret。`,
        warnings: result.warnings,
      });
      await onWorkspaceChanged();
    } catch (error) {
      setImportSummary(null);
      setImportError(normalizeError(error));
    } finally {
      setBusy(false);
    }
  };

  const harOptions = () => ({
    collection_name: harCollectionName.trim() || null,
    filter_static_assets: harFilterStatic,
    strip_browser_headers: harStripBrowserHeaders,
    deduplicate: harDeduplicate,
  });

  const importPostmanFile = async () => {
    try {
      const path = await backend.pickOpenFile({
        title: "选择 Postman 集合或环境 JSON",
        filters: JSON_FILTERS,
      });
      if (path) {
        await runStandardImport(() => backend.importPostmanFile(path));
      }
    } catch (error) {
      setImportSummary(null);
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
        await runStandardImport(() => backend.importEnvironmentFile(path));
      }
    } catch (error) {
      setImportSummary(null);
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
        await runStandardImport(() => backend.importOpenApiFile(path, openApiGrouping));
      }
    } catch (error) {
      setImportSummary(null);
      setImportError(normalizeError(error));
    }
  };

  const importInsomniaFile = async () => {
    try {
      const path = await backend.pickOpenFile({
        title: "选择 Insomnia v4 导出文件（JSON 或 YAML）",
        filters: INSOMNIA_FILTERS,
      });
      if (path) {
        await runInsomniaImport(() => backend.importInsomniaFile(path));
      }
    } catch (error) {
      setImportSummary(null);
      setImportError(normalizeError(error));
    }
  };

  const importHarFile = async () => {
    try {
      const path = await backend.pickOpenFile({
        title: "选择 HAR 1.2 文件（.har）",
        filters: HAR_FILTERS,
      });
      if (path) {
        await runHarImport(() => backend.importHarFile(path, harOptions()));
      }
    } catch (error) {
      setImportSummary(null);
      setImportError(normalizeError(error));
    }
  };

  const clearPreview = () => {
    setExportPayload(null);
    setExportMessage("");
    setExportError(null);
    setCopiedExport(false);
  };

  const runExport = async (
    kind: "json" | "markdown",
    action: () => Promise<ExportPayload>,
  ) => {
    if (busy) return;
    setBusy(true);
    clearPreview();
    try {
      const payload = await action();
      setExportKind(kind);
      setExportPreviewMode("source");
      setExportPayload(payload);
    } catch (error) {
      setExportPayload(null);
      setExportError(normalizeError(error));
    } finally {
      setBusy(false);
    }
  };

  useEffect(() => {
    if (!autoExportMarkdown || autoExportTriggeredRef.current || !exportCollectionId) {
      return;
    }
    autoExportTriggeredRef.current = true;
    const targetCollectionId = exportCollectionId;
    const targetFolderId =
      mdFolderId && exportFolderOptions.some((o) => o.value === mdFolderId)
        ? mdFolderId
        : null;
    void runExport("markdown", () =>
      backend.exportMarkdown(
        targetCollectionId,
        {
          include_toc: mdIncludeToc,
          include_curl: mdIncludeCurl,
          include_disabled: mdIncludeDisabled,
          include_secrets: false,
        },
        targetFolderId,
      ),
    );
  }, [
    autoExportMarkdown,
    backend,
    exportCollectionId,
    exportFolderOptions,
    mdFolderId,
    mdIncludeCurl,
    mdIncludeDisabled,
    mdIncludeToc,
  ]);

  const copyExportContent = async () => {
    if (!exportPayload) return;
    try {
      await navigator.clipboard.writeText(exportPayload.content);
      setCopiedExport(true);
      window.setTimeout(() => setCopiedExport(false), 1800);
    } catch {
      setExportError({ kind: "internal", message: "无法访问剪贴板，请手动复制" });
    }
  };

  const saveExportFile = async () => {
    if (!exportPayload || busy) return;
    setBusy(true);
    try {
      const path = await backend.pickSaveFile({
        title: exportKind === "markdown" ? "保存 Markdown API 文档" : "保存导出文件",
        default_file_name: exportPayload.file_name,
        filters: exportKind === "markdown" ? MARKDOWN_FILTERS : JSON_FILTERS,
      });
      if (!path) return;
      const written = await backend.writeTextFile(path, exportPayload.content);
      setExportMessage(`已导出到 ${written}`);
    } catch (error) {
      setExportError(normalizeError(error));
    } finally {
      setBusy(false);
    }
  };

  const parsedMdBlocks = useMemo(() => {
    if (exportKind !== "markdown" || !exportPayload || exportPreviewMode !== "preview") {
      return [];
    }
    return parseMarkdown(exportPayload.content);
  }, [exportKind, exportPayload, exportPreviewMode]);

  return (
    <Modal label="导入导出" onClose={onClose} className="wide import-export-modal">
      <div className="modal-header">
        <div className="modal-title-with-icon">
          <ArrowDownUp size={16} strokeWidth={1.85} aria-hidden="true" />
          <h2>导入 / 导出</h2>
        </div>
        <button type="button" className="secondary-button small" onClick={onClose}>
          <X size={13} strokeWidth={1.9} aria-hidden="true" />
          关闭
        </button>
      </div>

      <div className="modal-body two-column">
        <section className="modal-section">
          <div className="section-head">
            <h3>
              <Upload size={13} strokeWidth={1.9} aria-hidden="true" /> 导入集合 / 环境
            </h3>
            <span className="hint">支持拖拽文件到主窗口自动嗅探导入</span>
          </div>

          <div className="subtabs" role="tablist" aria-label="导入格式">
            {(
              [
                ["postman", "Postman / 环境"],
                ["openapi", "OpenAPI / Swagger"],
                ["insomnia", "Insomnia v4"],
                ["har", "HAR 1.2"],
              ] as [ImportTab, string][]
            ).map(([id, label]) => (
              <button
                key={id}
                type="button"
                role="tab"
                aria-selected={importTab === id}
                className={`subtab${importTab === id ? " active" : ""}`}
                onClick={() => {
                  setImportTab(id);
                  setImportError(null);
                }}
              >
                {label}
              </button>
            ))}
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
                  onClick={() =>
                    void runStandardImport(() => backend.importPostmanText(postmanText))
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
                    void runStandardImport(() => backend.importEnvironmentText(postmanText))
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
            </>
          )}

          {importTab === "openapi" && (
            <>
              <div className="field">
                <span>分组方式</span>
                <SelectMenu
                  ariaLabel="OpenAPI 分组方式"
                  value={openApiGrouping}
                  disabled={busy}
                  options={openApiGroupingOptions}
                  onChange={setOpenApiGrouping}
                />
              </div>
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
                    void runStandardImport(() =>
                      backend.importOpenApiText(openApiText, openApiGrouping),
                    )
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

          {importTab === "insomnia" && (
            <>
              <textarea
                className="code-textarea"
                aria-label="Insomnia 文档文本"
                rows={6}
                spellCheck={false}
                placeholder="粘贴 Insomnia v4 导出内容（JSON 或 YAML）"
                value={insomniaText}
                onChange={(event) => setInsomniaText(event.target.value)}
              />
              <p className="hint">
                自动映射工作区目录树、请求、鉴权与环境变量；全量校验与重名预检通过后再原子落盘。
              </p>
              <div className="button-row">
                <button
                  type="button"
                  className="primary-button small"
                  disabled={busy || !insomniaText.trim()}
                  onClick={() =>
                    void runInsomniaImport(() => backend.importInsomniaText(insomniaText))
                  }
                >
                  导入 Insomnia 文本
                </button>
                <button
                  type="button"
                  className="secondary-button small"
                  disabled={busy}
                  onClick={() => void importInsomniaFile()}
                >
                  从文件导入 Insomnia
                </button>
              </div>
            </>
          )}

          {importTab === "har" && (
            <>
              <label className="field">
                <span>目标集合名称（可选）</span>
                <input
                  type="text"
                  aria-label="HAR 集合名称"
                  placeholder="留空则自动使用文件名或默认名称"
                  value={harCollectionName}
                  disabled={busy}
                  onChange={(event) => setHarCollectionName(event.target.value)}
                />
              </label>

              <div className="har-options-box">
                <label className="checkbox-field">
                  <input
                    type="checkbox"
                    aria-label="过滤静态资源"
                    checked={harFilterStatic}
                    disabled={busy}
                    onChange={(event) => setHarFilterStatic(event.target.checked)}
                  />
                  过滤常见静态资源（图片 / 字体 / CSS / JS / SourceMap）
                </label>
                <label className="checkbox-field">
                  <input
                    type="checkbox"
                    aria-label="剔除浏览器噪声头"
                    checked={harStripBrowserHeaders}
                    disabled={busy}
                    onChange={(event) => setHarStripBrowserHeaders(event.target.checked)}
                  />
                  剔除浏览器伪头与 sec-* 噪声请求头（Authorization / Cookie / X-API-Key 自动标记敏感）
                </label>
                <label className="checkbox-field">
                  <input
                    type="checkbox"
                    aria-label="按方法与 URL 去重"
                    checked={harDeduplicate}
                    disabled={busy}
                    onChange={(event) => setHarDeduplicate(event.target.checked)}
                  />
                  按 HTTP 方法与 URL 去重重复请求
                </label>
              </div>

              <textarea
                className="code-textarea"
                aria-label="HAR JSON 文本"
                rows={5}
                spellCheck={false}
                placeholder='粘贴浏览器 DevTools 导出的 HAR 1.2 JSON（含 {"log":{"entries":[...]}}）'
                value={harText}
                onChange={(event) => setHarText(event.target.value)}
              />
              <div className="button-row">
                <button
                  type="button"
                  className="primary-button small"
                  disabled={busy || !harText.trim()}
                  onClick={() =>
                    void runHarImport(() => backend.importHarText(harText, harOptions()))
                  }
                >
                  导入 HAR 文本
                </button>
                <button
                  type="button"
                  className="secondary-button small"
                  disabled={busy}
                  onClick={() => void importHarFile()}
                >
                  从文件导入 HAR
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

          {importSummary && (
            <div className="banner success" role="status" data-testid="import-success">
              <strong>导入成功：{importSummary.headline}</strong>
              {importSummary.detail && <p>{importSummary.detail}</p>}
              {importSummary.warnings.length > 0 ? (
                <div data-testid="import-warnings">
                  <p>以下字段无法转换（共 {importSummary.warnings.length} 项）：</p>
                  <ul>
                    {importSummary.warnings.map((warning, index) => (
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
          <h3>
            <Download size={13} strokeWidth={1.9} aria-hidden="true" /> 导出 JSON / Markdown 文档
          </h3>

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
            包含敏感变量明文（默认不包含，仅保留 {"{{变量}}"} 引用并脱敏敏感值）
          </label>

          <div className="export-row">
            <div className="export-select-flex">
              <SelectMenu
                ariaLabel="导出集合"
                value={exportCollectionId}
                disabled={busy || collections.length === 0}
                options={collectionOptions}
                onChange={(nextId) => {
                  clearPreview();
                  setIncludeSecrets(false);
                  setExportCollectionId(nextId);
                }}
              />
            </div>
            <button
              type="button"
              className="secondary-button small"
              disabled={busy || !exportCollectionId}
              onClick={() =>
                void runExport("json", () =>
                  backend.exportCollection(exportCollectionId, includeSecrets),
                )
              }
            >
              导出集合
            </button>
          </div>

          <div className="export-row">
            <div className="export-select-flex">
              <SelectMenu
                ariaLabel="导出环境"
                value={exportEnvironmentId}
                disabled={busy || environments.length === 0}
                options={environmentOptions}
                onChange={(nextId) => {
                  clearPreview();
                  setIncludeSecrets(false);
                  setExportEnvironmentId(nextId);
                }}
              />
            </div>
            <button
              type="button"
              className="secondary-button small"
              disabled={busy || !exportEnvironmentId}
              onClick={() =>
                void runExport("json", () =>
                  backend.exportEnvironment(exportEnvironmentId, includeSecrets),
                )
              }
            >
              导出环境
            </button>
          </div>

          <div className="export-markdown-card" data-testid="markdown-export-section">
            <div className="section-head">
              <strong>
                <FileText size={13} strokeWidth={1.85} aria-hidden="true" /> Markdown API 文档
              </strong>
              <span className="hint">可直接提交至 Git 仓库</span>
            </div>

            <div className="export-row">
              <div className="export-select-flex">
                <SelectMenu
                  ariaLabel="Markdown 导出范围"
                  size="sm"
                  value={mdFolderId}
                  disabled={busy || !exportCollectionId}
                  options={exportFolderOptions}
                  onChange={(next) => {
                    clearPreview();
                    setMdFolderId(next);
                  }}
                />
              </div>
              <button
                type="button"
                className="primary-button small"
                disabled={busy || !exportCollectionId}
                onClick={() =>
                  void runExport("markdown", () =>
                    backend.exportMarkdown(
                      exportCollectionId,
                      {
                        include_toc: mdIncludeToc,
                        include_curl: mdIncludeCurl,
                        include_disabled: mdIncludeDisabled,
                        include_secrets: includeSecrets,
                      },
                      mdFolderId || null,
                    ),
                  )
                }
              >
                导出 Markdown 文档
              </button>
            </div>

            <div className="button-row">
              <label className="checkbox-field">
                <input
                  type="checkbox"
                  aria-label="Markdown 包含目录"
                  checked={mdIncludeToc}
                  disabled={busy}
                  onChange={(event) => setMdIncludeToc(event.target.checked)}
                />
                包含目录
              </label>
              <label className="checkbox-field">
                <input
                  type="checkbox"
                  aria-label="Markdown 包含 cURL 示例"
                  checked={mdIncludeCurl}
                  disabled={busy}
                  onChange={(event) => setMdIncludeCurl(event.target.checked)}
                />
                包含 cURL 示例
              </label>
              <label className="checkbox-field">
                <input
                  type="checkbox"
                  aria-label="Markdown 包含已禁用项"
                  checked={mdIncludeDisabled}
                  disabled={busy}
                  onChange={(event) => setMdIncludeDisabled(event.target.checked)}
                />
                包含已禁用参数
              </label>
            </div>
          </div>

          {exportError && (
            <div className="banner error" role="alert" data-testid="export-error">
              <strong>{errorKindLabel(exportError)}</strong>
              <p>{exportError.message}</p>
            </div>
          )}

          {exportPayload && (
            <div className="export-preview" data-testid="export-preview">
              <div className="section-head">
                <p className="hint">
                  文件：{exportPayload.file_name}（
                  {exportPayload.include_secrets ? "包含敏感明文" : "已脱敏，不含敏感明文"}）
                </p>
                {exportKind === "markdown" && (
                  <div className="toggle-group" role="group" aria-label="Markdown 导出预览模式">
                    <button
                      type="button"
                      className={`toggle-button${exportPreviewMode === "source" ? " active" : ""}`}
                      aria-pressed={exportPreviewMode === "source"}
                      onClick={() => setExportPreviewMode("source")}
                    >
                      <FileCode2 size={12} strokeWidth={1.85} aria-hidden="true" />
                      源码
                    </button>
                    <button
                      type="button"
                      className={`toggle-button${exportPreviewMode === "preview" ? " active" : ""}`}
                      aria-pressed={exportPreviewMode === "preview"}
                      onClick={() => setExportPreviewMode("preview")}
                    >
                      <Eye size={12} strokeWidth={1.85} aria-hidden="true" />
                      预览
                    </button>
                  </div>
                )}
              </div>

              {exportKind === "markdown" && exportPreviewMode === "preview" ? (
                <div
                  className="md-note-preview export-md-preview"
                  data-testid="markdown-export-preview"
                >
                  {renderMdBlocks(parsedMdBlocks, "export-md")}
                </div>
              ) : (
                <textarea
                  className="code-textarea"
                  aria-label="导出内容"
                  rows={8}
                  readOnly
                  value={exportPayload.content}
                />
              )}

              <div className="button-row">
                <button
                  type="button"
                  className="secondary-button small"
                  disabled={busy}
                  onClick={() => void copyExportContent()}
                >
                  {copiedExport ? (
                    <Check size={12} strokeWidth={2.2} aria-hidden="true" />
                  ) : (
                    <Copy size={12} strokeWidth={1.85} aria-hidden="true" />
                  )}
                  {copiedExport ? "已复制" : "复制内容"}
                </button>
                <button
                  type="button"
                  className="primary-button small"
                  disabled={busy}
                  onClick={() => void saveExportFile()}
                >
                  <Download size={12} strokeWidth={1.85} aria-hidden="true" />
                  保存导出文件
                </button>
              </div>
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
