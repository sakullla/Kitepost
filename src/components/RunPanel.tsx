import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Download, Play, Square } from "lucide-react";

import type { Backend } from "../backend";
import {
  collectFolderOptions,
  errorKindLabel,
  formatBytes,
  normalizeError,
  parseMissingVariables,
  requestStatusLabel,
  statusCodeClass,
} from "../lib";
import type {
  Collection,
  Environment,
  KitepostError,
  ReportFormat,
  RequestResultDto,
  RunEventPayload,
  RunProgress,
  RunResultDto,
  RunSummary,
} from "../types";
import { AssertionList, ScriptErrorList } from "./ResponsePanel";
import { SelectMenu, type SelectOption } from "./ui/SelectMenu";

export interface ExternalRunTrigger {
  id: number;
  collectionId: string;
  folder: string | null;
}

interface RunPanelProps {
  backend: Backend;
  collections: Collection[];
  environments: Environment[];
  activeEnvironmentId: string | null;
  externalTrigger?: ExternalRunTrigger | null;
  onFinished?: () => void;
}

interface LiveRequest {
  request_id: string;
  path: string;
  status: RequestResultDto["status"];
  http_status?: number | null;
  duration_ms: number;
}

type ResultFilter = "all" | "failed" | "passed";

const RUN_EVENTS = [
  "run_started",
  "request_started",
  "request_finished",
  "run_progress",
  "run_finished",
] as const;
type BufferedRunEvent = Extract<RunEventPayload, { type: (typeof RUN_EVENTS)[number] }>;

function initialProgress(runId: string, total: number): RunProgress {
  return {
    run_id: runId,
    total,
    processed: 0,
    passed: 0,
    failed: 0,
    cancelled: 0,
    not_executed: 0,
    assertions_total: 0,
    assertions_passed: 0,
    assertions_failed: 0,
    script_failures: 0,
    current_index: null,
    current_path: null,
    finished: false,
  };
}

function emptySummary(total: number, progress?: RunProgress | null): RunSummary {
  return {
    total,
    passed: progress?.passed ?? 0,
    failed: progress?.failed ?? 0,
    cancelled: progress?.cancelled ?? 0,
    not_executed: progress?.not_executed ?? 0,
    requests_sent: 0,
    assertions_total: progress?.assertions_total ?? 0,
    assertions_passed: progress?.assertions_passed ?? 0,
    assertions_failed: progress?.assertions_failed ?? 0,
    script_failures: progress?.script_failures ?? 0,
  };
}

function RequestDetail({ result }: { result: RequestResultDto }) {
  const missing = parseMissingVariables(result.error);
  const summary =
    result.response_summary ??
    (result.response
      ? {
          status: result.response.status,
          status_text: result.response.status_text,
          content_type: result.response.content_type ?? null,
          body_len: result.response.body_len,
          body_preview: result.response.body_text.slice(0, 4096),
          body_truncated: result.response.body_truncated || result.response.body_text.length > 4096,
          url: result.response.url,
          duration_ms: result.response.duration_ms,
        }
      : null);

  return (
    <div className="run-request-detail" data-testid="run-request-detail">
      <h4>{result.path}</h4>
      <div className="response-meta">
        <span className={`badge ${result.status === "passed" ? "ok" : "bad"}`}>
          {requestStatusLabel(result.status)}
        </span>
        <span className="meta-chip">{result.method}</span>
        {result.http_status !== undefined && result.http_status !== null && (
          <span className={`status-pill ${statusCodeClass(result.http_status)}`}>
            状态 {result.http_status}
          </span>
        )}
        <span className="meta-chip">耗时 {result.duration_ms} ms</span>
        {!result.request_sent && (
          <span className="meta-chip">
            {result.status === "not_executed" ? "未执行（未发送）" : "请求未发送"}
          </span>
        )}
      </div>

      {result.status === "not_executed" && (
        <p className="hint">运行已停止，该请求未发送。</p>
      )}

      {result.error && (
        <div className="banner error" role="alert">
          <strong>{errorKindLabel(result.error)}</strong>
          <p>{result.error.message}</p>
          {missing.length > 0 && (
            <ul>
              {missing.map((variable, index) => (
                <li key={index}>
                  变量 <code>{variable.name}</code>（{variable.location}: {variable.field}）
                </li>
              ))}
            </ul>
          )}
        </div>
      )}

      {summary && (
        <section className="run-response-summary" data-testid="run-response-summary" aria-label="响应摘要">
          <h5>响应摘要（已脱敏）</h5>
          <div className="response-meta">
            <span className={`status-pill ${statusCodeClass(summary.status)}`}>
              {summary.status} {summary.status_text}
            </span>
            {summary.content_type && <span className="meta-chip">{summary.content_type}</span>}
            <span className="meta-chip">大小 {formatBytes(summary.body_len)}</span>
            <span className="meta-chip">耗时 {summary.duration_ms} ms</span>
          </div>
          {summary.url && <p className="hint response-url">{summary.url}</p>}
          {summary.body_preview ? (
            <pre className="run-response-preview">{summary.body_preview}</pre>
          ) : (
            <p className="muted">响应正文为空。</p>
          )}
          {summary.body_truncated && (
            <p className="hint">响应摘要已截断，完整内容不会写入历史记录。</p>
          )}
        </section>
      )}

      <ScriptErrorList result={result} />
      <AssertionList assertions={result.assertions} />
      {result.assertions.length === 0 &&
        result.script_errors.length === 0 &&
        !result.error &&
        !summary && <p className="muted">该请求没有断言或脚本错误。</p>}
    </div>
  );
}

export function RunPanel({
  backend,
  collections,
  environments,
  activeEnvironmentId,
  externalTrigger,
  onFinished,
}: RunPanelProps) {
  const [collectionId, setCollectionId] = useState("");
  const [folder, setFolder] = useState("");
  const [running, setRunning] = useState(false);
  const [stopping, setStopping] = useState(false);
  const [runId, setRunId] = useState<string | null>(null);
  const [total, setTotal] = useState(0);
  const [progress, setProgress] = useState<RunProgress | null>(null);
  const [liveRequests, setLiveRequests] = useState<LiveRequest[]>([]);
  const [result, setResult] = useState<RunResultDto | null>(null);
  const [resultFilter, setResultFilter] = useState<ResultFilter>("all");
  const [selectedIndex, setSelectedIndex] = useState<number | null>(null);
  const [error, setError] = useState<KitepostError | null>(null);
  const [exporting, setExporting] = useState(false);
  const [exportStatus, setExportStatus] = useState<{ kind: "info" | "error"; text: string } | null>(null);

  const runIdRef = useRef<string | null>(null);
  const startingRef = useRef(false);
  const completedRef = useRef<string | null>(null);
  const pendingEventsRef = useRef<BufferedRunEvent[]>([]);
  const finishedRef = useRef(onFinished);
  finishedRef.current = onFinished;
  const lastTriggerIdRef = useRef<number | null>(null);

  const applyEvent = useCallback(
    (incoming: BufferedRunEvent) => {
      if (completedRef.current === incoming.run_id) return;
      switch (incoming.type) {
        case "run_started":
          setTotal(incoming.total);
          setProgress(initialProgress(incoming.run_id, incoming.total));
          break;
        case "request_started":
          setProgress((current) => ({
            ...(current ?? initialProgress(incoming.run_id, 0)),
            run_id: incoming.run_id,
            current_index: incoming.index,
            current_path: incoming.path,
          }));
          break;
        case "request_finished":
          setLiveRequests((current) => [
            ...current.filter((item) => item.request_id !== incoming.request_id),
            {
              request_id: incoming.request_id,
              path: incoming.path,
              status: incoming.status,
              http_status: incoming.http_status,
              duration_ms: incoming.duration_ms,
            },
          ]);
          break;
        case "run_progress":
          setProgress(incoming.progress);
          break;
        case "run_finished": {
          setProgress(incoming.progress);
          setRunning(false);
          setStopping(false);
          const finishedRunId = incoming.run_id;
          completedRef.current = finishedRunId;
          backend
            .getRunResult(finishedRunId)
            .then((runResult) => {
              if (runIdRef.current !== finishedRunId) {
                return;
              }
              setResult(runResult);
              setResultFilter("all");
              setSelectedIndex(null);
              finishedRef.current?.();
            })
            .catch((err) => {
              if (runIdRef.current === finishedRunId) {
                setError(normalizeError(err));
              }
            });
          break;
        }
      }
    },
    [backend],
  );

  const handleIncoming = useCallback(
    (incoming: BufferedRunEvent) => {
      if (startingRef.current) {
        pendingEventsRef.current.push(incoming);
        return;
      }
      if (runIdRef.current === null || incoming.run_id !== runIdRef.current) {
        return;
      }
      applyEvent(incoming);
    },
    [applyEvent],
  );

  const selectedCollection = useMemo(
    () => collections.find((collection) => collection.id === collectionId) ?? null,
    [collections, collectionId],
  );
  const folderOptions = useMemo(
    () => (selectedCollection ? collectFolderOptions(selectedCollection) : []),
    [selectedCollection],
  );

  useEffect(() => {
    if (!running && folder && !folderOptions.some((option) => option.path === folder)) {
      setFolder("");
    }
  }, [folder, folderOptions, running]);

  useEffect(() => {
    if (collections.length === 0) {
      setCollectionId("");
      return;
    }
    setCollectionId((current) => {
      if (current && collections.some((collection) => collection.id === current)) {
        return current;
      }
      return collections[0].id;
    });
  }, [collections]);

  useEffect(() => {
    let disposed = false;
    const unlisteners: Array<() => void> = [];

    for (const name of RUN_EVENTS) {
      void backend
        .listen(name, handleIncoming)
        .then((unlisten) => {
          if (disposed) unlisten();
          else unlisteners.push(unlisten);
        })
        .catch((err) => {
          if (!disposed) setError(normalizeError(err));
        });
    }
    return () => {
      disposed = true;
      for (const unlisten of unlisteners) {
        unlisten();
      }
    };
  }, [backend, handleIncoming]);

  useEffect(() => {
    if (!running || !runId) return;
    let disposed = false;
    const timer = window.setTimeout(async () => {
      try {
        const snapshot = await backend.getRunProgress(runId);
        if (disposed || runIdRef.current !== runId || completedRef.current === runId) return;
        handleIncoming({
          type: snapshot.finished ? "run_finished" : "run_progress",
          run_id: runId,
          progress: snapshot,
        });
      } catch (err) {
        if (disposed || runIdRef.current !== runId || completedRef.current === runId) return;
        setError(normalizeError(err));
        setStopping(false);
        setRunning(false);
      }
    }, 2000);
    return () => {
      disposed = true;
      window.clearTimeout(timer);
    };
  }, [backend, handleIncoming, progress, runId, running]);

  const startRunFor = useCallback(
    async (targetCollectionId: string, targetFolder: string | null) => {
      if (!targetCollectionId || running || startingRef.current) {
        return;
      }
      startingRef.current = true;
      completedRef.current = null;
      pendingEventsRef.current = [];
      runIdRef.current = null;
      setRunId(null);
      setError(null);
      setExportStatus(null);
      setResult(null);
      setResultFilter("all");
      setSelectedIndex(null);
      setLiveRequests([]);
      setProgress(null);
      setTotal(0);
      setStopping(false);
      setRunning(true);
      try {
        const response = await backend.startRun({
          collection_id: targetCollectionId,
          folder: targetFolder || null,
          environment_id: activeEnvironmentId,
          timeout_ms: null,
        });
        const newRunId = response.run_id;
        runIdRef.current = newRunId;
        setRunId(newRunId);
        setTotal(response.total);
        setRunning(true);
        setProgress(initialProgress(newRunId, response.total));
        const buffered = pendingEventsRef.current;
        pendingEventsRef.current = [];
        startingRef.current = false;
        for (const incoming of buffered) {
          if (incoming.run_id === newRunId) {
            applyEvent(incoming);
          }
        }
      } catch (err) {
        startingRef.current = false;
        pendingEventsRef.current = [];
        runIdRef.current = null;
        setRunId(null);
        setRunning(false);
        setStopping(false);
        setError(normalizeError(err));
      }
    },
    [activeEnvironmentId, applyEvent, backend, running],
  );

  // React to external triggers from Sidebar right-click ("运行此集合" / "运行此文件夹").
  useEffect(() => {
    if (!externalTrigger || lastTriggerIdRef.current === externalTrigger.id) {
      return;
    }
    lastTriggerIdRef.current = externalTrigger.id;
    setCollectionId(externalTrigger.collectionId);
    setFolder(externalTrigger.folder ?? "");
    void startRunFor(externalTrigger.collectionId, externalTrigger.folder);
  }, [externalTrigger, startRunFor]);

  const start = async () => {
    await startRunFor(collectionId, folder || null);
  };

  const stop = async () => {
    if (!runId || !running || stopping) {
      return;
    }
    setStopping(true);
    try {
      await backend.stopRun(runId);
    } catch (err) {
      setError(normalizeError(err));
      setStopping(false);
    }
  };

  const exportReport = async (format: ReportFormat) => {
    if (!result || exporting) return;
    setExporting(true);
    setExportStatus(null);
    try {
      const payload = await backend.exportRunReport(result.run_id, format);
      const path = await backend.pickSaveFile({
        title: format === "json" ? "导出 JSON 运行报告" : "导出文本运行报告",
        default_file_name: payload.file_name,
        filters:
          format === "json"
            ? [{ name: "JSON", extensions: ["json"] }]
            : [{ name: "文本", extensions: ["txt"] }],
      });
      if (!path) return;
      const written = await backend.writeTextFile(path, payload.content);
      setExportStatus({ kind: "info", text: `已导出报告到 ${written}` });
    } catch (err) {
      setExportStatus({ kind: "error", text: normalizeError(err).message });
    } finally {
      setExporting(false);
    }
  };

  const summary = result?.summary ?? null;
  const progressView = progress;
  const processed = progressView?.processed ?? liveRequests.length;
  const progressTotal = progressView?.total || total;
  const percent =
    progressTotal > 0 ? Math.min(100, Math.round((processed / progressTotal) * 100)) : 0;

  const filteredRequests = useMemo(() => {
    if (!result) return [];
    return result.requests
      .map((req, originalIndex) => ({ req, originalIndex }))
      .filter(({ req }) => {
        if (resultFilter === "failed") return req.status === "failed";
        if (resultFilter === "passed") return req.status === "passed";
        return true;
      });
  }, [result, resultFilter]);

  const selectedRequest =
    result && selectedIndex !== null ? result.requests[selectedIndex] ?? null : null;

  const collectionOptions = useMemo<SelectOption[]>(
    () =>
      collections.length === 0
        ? [{ value: "", label: "暂无集合", disabled: true }]
        : collections.map((collection) => ({
            value: collection.id,
            label: collection.name,
          })),
    [collections],
  );

  const folderSelectOptions = useMemo<SelectOption[]>(
    () => [
      { value: "", label: "全部请求" },
      ...folderOptions.map((option) => ({
        value: option.path,
        label: option.path,
      })),
    ],
    [folderOptions],
  );

  return (
    <aside className="run-panel" id="batch-runner" aria-label="批量运行面板">
      <h2>批量运行</h2>

      <div className="field">
        <span>集合</span>
        <SelectMenu
          ariaLabel="运行集合"
          size="sm"
          value={collectionId}
          disabled={running || collections.length === 0}
          options={collectionOptions}
          onChange={(nextId) => {
            setCollectionId(nextId);
            setFolder("");
          }}
        />
      </div>

      <div className="field">
        <span>文件夹（可选）</span>
        <SelectMenu
          ariaLabel="运行文件夹"
          size="sm"
          value={folder}
          disabled={running || !selectedCollection}
          options={folderSelectOptions}
          onChange={setFolder}
        />
      </div>

      <div className="field">
        <span>环境</span>
        <span className="meta-chip">
          {environments.find((environment) => environment.id === activeEnvironmentId)?.name ??
            "无环境"}
        </span>
      </div>

      <div className="button-row">
        <button
          type="button"
          className="primary-button"
          disabled={running || !collectionId}
          onClick={() => void start()}
        >
          <Play size={13} strokeWidth={2} aria-hidden="true" />
          开始运行
        </button>
        {running && (
          <button
            type="button"
            className="danger-button"
            disabled={stopping || !runId}
            onClick={() => void stop()}
          >
            <Square size={12} strokeWidth={2} aria-hidden="true" />
            {stopping ? "正在停止…" : "停止运行"}
          </button>
        )}
      </div>

      {error && (
        <div className="banner error" role="alert">
          <strong>{errorKindLabel(error)}</strong>
          <p>{error.message}</p>
        </div>
      )}

      {(running || progressView) && (
        <div className="run-progress-block" data-testid="run-progress">
          <div className="progress-head">
            <span>
              进度 {processed} / {progressTotal}
            </span>
            {progressView?.current_path && running && (
              <span className="current-path">当前：{progressView.current_path}</span>
            )}
          </div>
          <div className="progress-bar" aria-hidden="true">
            <div className="progress-fill" style={{ width: `${percent}%` }} />
          </div>
          {progressView && (
            <div className="progress-stats">
              <span>通过 {progressView.passed}</span>
              <span>失败 {progressView.failed}</span>
              <span>已取消 {progressView.cancelled}</span>
              <span>未执行 {progressView.not_executed}</span>
              <span>
                断言 {progressView.assertions_passed}/{progressView.assertions_total}
              </span>
            </div>
          )}
        </div>
      )}

      {running && liveRequests.length > 0 && !result && (
        <ul className="live-request-list">
          {liveRequests.map((item) => (
            <li key={item.request_id}>
              <span className={`badge ${item.status === "passed" ? "ok" : "bad"}`}>
                {requestStatusLabel(item.status)}
              </span>
              <span>{item.path}</span>
              {item.http_status ? <span className="meta-chip">{item.http_status}</span> : null}
            </li>
          ))}
        </ul>
      )}

      {result && summary && (
        <div className="run-result" data-testid="run-result">
          <div className="section-head">
            <h3>运行汇总</h3>
            <div className="button-row">
              <button
                type="button"
                className="secondary-button small"
                disabled={exporting}
                onClick={() => void exportReport("json")}
              >
                <Download size={12} strokeWidth={1.85} aria-hidden="true" />
                导出 JSON 报告
              </button>
              <button
                type="button"
                className="secondary-button small"
                disabled={exporting}
                onClick={() => void exportReport("text")}
              >
                <Download size={12} strokeWidth={1.85} aria-hidden="true" />
                导出文本报告
              </button>
            </div>
          </div>

          {exportStatus && (
            <div
              className={`banner ${exportStatus.kind === "error" ? "error" : "success"}`}
              role={exportStatus.kind === "error" ? "alert" : "status"}
              data-testid="run-export-status"
            >
              {exportStatus.text}
            </div>
          )}

          <div className="summary-grid" data-testid="run-summary">
            <span>总数 {summary.total}</span>
            <span>通过 {summary.passed}</span>
            <span>失败 {summary.failed}</span>
            <span>已取消 {summary.cancelled}</span>
            <span>未执行 {summary.not_executed}</span>
            <span>
              断言 {summary.assertions_passed}/{summary.assertions_total}
            </span>
            <span>断言失败 {summary.assertions_failed}</span>
            <span>脚本错误 {summary.script_failures}</span>
            <span>
              退出码 {result.exit_code}（{result.exit_reason}）
            </span>
            {result.stopped && <span className="badge bad">已手动停止</span>}
          </div>

          <div className="section-head">
            <h3>逐请求结果</h3>
            {result.requests.length > 0 && (
              <div className="toggle-group" role="group" aria-label="按结果状态筛选">
                <button
                  type="button"
                  className={`toggle-button ${resultFilter === "all" ? "active" : ""}`}
                  aria-pressed={resultFilter === "all"}
                  onClick={() => setResultFilter("all")}
                >
                  全部（{result.requests.length}）
                </button>
                <button
                  type="button"
                  className={`toggle-button ${resultFilter === "failed" ? "active" : ""}`}
                  aria-pressed={resultFilter === "failed"}
                  onClick={() => setResultFilter("failed")}
                >
                  仅失败（{summary.failed}）
                </button>
                <button
                  type="button"
                  className={`toggle-button ${resultFilter === "passed" ? "active" : ""}`}
                  aria-pressed={resultFilter === "passed"}
                  onClick={() => setResultFilter("passed")}
                >
                  仅通过（{summary.passed}）
                </button>
              </div>
            )}
          </div>

          <ul className="run-request-list">
            {filteredRequests.map(({ req: request, originalIndex }) => (
              <li key={`${request.request_id}-${originalIndex}`}>
                <button
                  type="button"
                  className={`run-request-item ${
                    selectedIndex === originalIndex ? "selected" : ""
                  } status-${request.status}`}
                  aria-label={`查看请求 ${request.path}`}
                  data-testid="run-request-item"
                  onClick={() => setSelectedIndex(originalIndex)}
                >
                  <span
                    className={`badge ${
                      request.status === "passed"
                        ? "ok"
                        : request.status === "not_executed"
                          ? "neutral"
                          : "bad"
                    }`}
                  >
                    {requestStatusLabel(request.status)}
                  </span>
                  <span className="run-request-path">{request.path}</span>
                  <span className="meta-chip">{request.method}</span>
                  {request.http_status !== undefined && request.http_status !== null && (
                    <span className={`meta-chip ${statusCodeClass(request.http_status)}`}>
                      {request.http_status}
                    </span>
                  )}
                  <span className="meta-chip">{request.duration_ms} ms</span>
                </button>
              </li>
            ))}
          </ul>

          {result.requests.length > 0 && filteredRequests.length === 0 && (
            <p className="muted">当前筛选条件下没有匹配的请求结果。</p>
          )}

          {selectedRequest && <RequestDetail result={selectedRequest} />}
          {result.requests.length === 0 && (
            <p className="muted">
              {emptySummary(result.summary.total, progressView).total === 0
                ? "集合中没有可运行的请求。"
                : "没有请求结果。"}
            </p>
          )}
        </div>
      )}
    </aside>
  );
}
