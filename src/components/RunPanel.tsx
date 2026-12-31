import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import type { Backend } from "../backend";
import {
  collectFolderOptions,
  errorKindLabel,
  normalizeError,
  parseMissingVariables,
  requestStatusLabel,
} from "../lib";
import type {
  Collection,
  Environment,
  KitepostError,
  RequestResultDto,
  RunProgress,
  RunResultDto,
  RunSummary,
} from "../types";
import { AssertionList, ScriptErrorList } from "./ResponsePanel";

interface RunPanelProps {
  backend: Backend;
  collections: Collection[];
  environments: Environment[];
  activeEnvironmentId: string | null;
  onFinished?: () => void;
}

interface LiveRequest {
  request_id: string;
  path: string;
  status: RequestResultDto["status"];
  http_status?: number | null;
  duration_ms: number;
}

type BufferedRunEvent =
  | { runId: string; kind: "run_started"; total: number }
  | { runId: string; kind: "request_started"; index: number; path: string }
  | {
      runId: string;
      kind: "request_finished";
      request_id: string;
      path: string;
      status: RequestResultDto["status"];
      http_status?: number | null;
      duration_ms: number;
    }
  | { runId: string; kind: "run_progress"; progress: RunProgress }
  | { runId: string; kind: "run_finished"; progress: RunProgress };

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
  return (
    <div className="run-request-detail" data-testid="run-request-detail">
      <h4>{result.path}</h4>
      <div className="response-meta">
        <span className={`badge ${result.status === "passed" ? "ok" : "bad"}`}>
          {requestStatusLabel(result.status)}
        </span>
        <span className="meta-chip">{result.method}</span>
        {result.http_status !== undefined && result.http_status !== null && (
          <span className="meta-chip">状态 {result.http_status}</span>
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

      <ScriptErrorList result={result} />
      <AssertionList assertions={result.assertions} />
      {result.assertions.length === 0 && result.script_errors.length === 0 && !result.error && (
        <p className="muted">该请求没有断言或脚本错误。</p>
      )}
    </div>
  );
}

export function RunPanel({
  backend,
  collections,
  environments,
  activeEnvironmentId,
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
  const [selectedIndex, setSelectedIndex] = useState<number | null>(null);
  const [error, setError] = useState<KitepostError | null>(null);

  const runIdRef = useRef<string | null>(null);
  const startingRef = useRef(false);
  const pendingEventsRef = useRef<BufferedRunEvent[]>([]);
  const finishedRef = useRef(onFinished);
  finishedRef.current = onFinished;

  const applyEvent = useCallback(
    (incoming: BufferedRunEvent) => {
      switch (incoming.kind) {
        case "run_started":
          setTotal(incoming.total);
          setProgress(initialProgress(incoming.runId, incoming.total));
          break;
        case "request_started":
          setProgress((current) => ({
            ...(current ?? initialProgress(incoming.runId, 0)),
            run_id: incoming.runId,
            current_index: incoming.index,
            current_path: incoming.path,
          }));
          break;
        case "request_finished":
          setLiveRequests((current) => [
            ...current.filter((item) => item.path !== incoming.path),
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
          const finishedRunId = incoming.runId;
          backend
            .getRunResult(finishedRunId)
            .then((runResult) => {
              if (runIdRef.current !== finishedRunId) {
                return;
              }
              setResult(runResult);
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
        // start_run may emit events before its invoke response returns the new
        // run_id. Buffer them so early events are replayed for the matching run
        // instead of being dropped or mixed with the previous run.
        pendingEventsRef.current.push(incoming);
        return;
      }
      if (runIdRef.current === null || incoming.runId !== runIdRef.current) {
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

    const register = async () => {
      const un1 = await backend.listen("run_started", (payload) => {
        handleIncoming({ runId: payload.run_id, kind: "run_started", total: payload.total });
      });
      if (disposed) {
        un1();
      } else {
        unlisteners.push(un1);
      }

      const un2 = await backend.listen("request_started", (payload) => {
        handleIncoming({
          runId: payload.run_id,
          kind: "request_started",
          index: payload.index,
          path: payload.path,
        });
      });
      if (disposed) {
        un2();
      } else {
        unlisteners.push(un2);
      }

      const un3 = await backend.listen("request_finished", (payload) => {
        handleIncoming({
          runId: payload.run_id,
          kind: "request_finished",
          request_id: payload.request_id,
          path: payload.path,
          status: payload.status,
          http_status: payload.http_status,
          duration_ms: payload.duration_ms,
        });
      });
      if (disposed) {
        un3();
      } else {
        unlisteners.push(un3);
      }

      const un4 = await backend.listen("run_progress", (payload) => {
        handleIncoming({ runId: payload.run_id, kind: "run_progress", progress: payload.progress });
      });
      if (disposed) {
        un4();
      } else {
        unlisteners.push(un4);
      }

      const un5 = await backend.listen("run_finished", (payload) => {
        handleIncoming({ runId: payload.run_id, kind: "run_finished", progress: payload.progress });
      });
      if (disposed) {
        un5();
      } else {
        unlisteners.push(un5);
      }
    };

    void register();
    return () => {
      disposed = true;
      for (const unlisten of unlisteners) {
        unlisten();
      }
    };
  }, [backend, handleIncoming]);

  const start = async () => {
    if (!collectionId || running || startingRef.current) {
      return;
    }
    // Reset and buffer before invoking start_run: events may arrive before the
    // invoke response returns the new run_id, and a previous run_id must never
    // filter the new run's events.
    startingRef.current = true;
    pendingEventsRef.current = [];
    runIdRef.current = null;
    setRunId(null);
    setError(null);
    setResult(null);
    setSelectedIndex(null);
    setLiveRequests([]);
    setProgress(null);
    setTotal(0);
    setStopping(false);
    setRunning(true);
    try {
      const response = await backend.startRun({
        collection_id: collectionId,
        folder: folder || null,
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
        if (incoming.runId === newRunId) {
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

  const summary = result?.summary ?? null;
  const progressView = progress;
  const processed = progressView?.processed ?? liveRequests.length;
  const progressTotal = progressView?.total || total;
  const percent =
    progressTotal > 0 ? Math.min(100, Math.round((processed / progressTotal) * 100)) : 0;
  const selectedRequest =
    result && selectedIndex !== null ? result.requests[selectedIndex] ?? null : null;

  return (
    <aside className="run-panel" aria-label="批量运行面板">
      <h2>批量运行</h2>

      <label className="field">
        <span>集合</span>
        <select
          aria-label="运行集合"
          value={collectionId}
          disabled={running}
          onChange={(event) => {
            setCollectionId(event.target.value);
            setFolder("");
          }}
        >
          {collections.length === 0 && <option value="">暂无集合</option>}
          {collections.map((collection) => (
            <option key={collection.id} value={collection.id}>
              {collection.name}
            </option>
          ))}
        </select>
      </label>

      <label className="field">
        <span>文件夹（可选）</span>
        <select
          aria-label="运行文件夹"
          value={folder}
          disabled={running || !selectedCollection}
          onChange={(event) => setFolder(event.target.value)}
        >
          <option value="">全部请求</option>
          {folderOptions.map((option) => (
            <option key={option.folder.id} value={option.path}>
              {option.path}
            </option>
          ))}
        </select>
      </label>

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
          开始运行
        </button>
        {running && (
          <button
            type="button"
            className="danger-button"
            disabled={stopping || !runId}
            onClick={() => void stop()}
          >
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
            <li key={item.path}>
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
          <h3>运行汇总</h3>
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

          <h3>逐请求结果</h3>
          <ul className="run-request-list">
            {result.requests.map((request, index) => (
              <li key={`${request.request_id}-${index}`}>
                <button
                  type="button"
                  className={`run-request-item ${
                    selectedIndex === index ? "selected" : ""
                  } status-${request.status}`}
                  aria-label={`查看请求 ${request.path}`}
                  data-testid="run-request-item"
                  onClick={() => setSelectedIndex(index)}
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
                    <span className="meta-chip">{request.http_status}</span>
                  )}
                  <span className="meta-chip">{request.duration_ms} ms</span>
                </button>
              </li>
            ))}
          </ul>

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
