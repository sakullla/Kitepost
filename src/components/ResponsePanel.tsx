import { useEffect, useState } from "react";

import {
  errorKindLabel,
  formatJson,
  locationLabel,
  parseMissingVariables,
  requestStatusLabel,
  scriptFailureKindLabel,
  stageLabel,
} from "../lib";
import type { AssertionResult, KitepostError, RequestResultDto, ResponsePayload } from "../types";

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

function ResponseBody({ response }: { response: ResponsePayload }) {
  const hasJson = response.body_json !== undefined && response.body_json !== null;
  const [view, setView] = useState<"formatted" | "raw">(hasJson ? "formatted" : "raw");

  useEffect(() => {
    setView(hasJson ? "formatted" : "raw");
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [response]);

  const formatted = hasJson ? formatJson(response.body_json) : response.body_text;
  return (
    <section className="response-section" aria-label="响应正文">
      <div className="section-head">
        <h3>响应正文</h3>
        {hasJson && (
          <div className="toggle-group" role="group" aria-label="响应正文显示方式">
            <button
              type="button"
              className={`toggle-button ${view === "formatted" ? "active" : ""}`}
              aria-pressed={view === "formatted"}
              onClick={() => setView("formatted")}
            >
              格式化
            </button>
            <button
              type="button"
              className={`toggle-button ${view === "raw" ? "active" : ""}`}
              aria-pressed={view === "raw"}
              onClick={() => setView("raw")}
            >
              原文
            </button>
          </div>
        )}
      </div>
      <pre className="response-body" data-testid="response-body">
        {view === "formatted" ? formatted : response.body_text}
      </pre>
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
  onCancel: () => void;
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

export function ResponsePanel({ state, onCancel }: ResponsePanelProps) {
  const { loading, result, error, locallyCancelled } = state;

  return (
    <section className="response-panel" aria-label="响应查看">
      <div className="section-head">
        <h2>响应</h2>
        {loading && (
          <button type="button" className="danger-button" onClick={onCancel}>
            取消当前请求
          </button>
        )}
      </div>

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
          <div className="response-meta">
            <span
              className={`badge ${result.status === "passed" ? "ok" : "bad"}`}
              data-testid="result-status"
            >
              {requestStatusLabel(result.status)}
            </span>
            {result.path && <span className="meta-chip">{result.path}</span>}
            {result.response && (
              <>
                <span className="status-pill" data-testid="response-status">
                  {result.response.status} {result.response.status_text}
                </span>
                <span className="meta-chip" data-testid="response-duration">
                  耗时 {result.response.duration_ms} ms
                </span>
                <span className="meta-chip">大小 {result.response.body_len} 字节</span>
              </>
            )}
            {result.request_sent && !result.response && (
              <span className="meta-chip">已发送</span>
            )}
            {!result.request_sent && (
              <span className="meta-chip" data-testid="request-not-sent">
                请求未发送
              </span>
            )}
          </div>

          {result.error && <ErrorBanner error={result.error} />}

          {!result.response && result.script_errors.length > 0 && !result.request_sent && (
            <p className="hint">前置脚本失败，请求未发送。</p>
          )}

          <ScriptErrorList result={result} />

          {result.response && (
            <>
              <p className="hint response-url">请求地址：{result.response.url}</p>
              <section className="response-section" aria-label="响应头">
                <h3>响应头</h3>
                {result.response.headers.length === 0 ? (
                  <p className="muted">无响应头</p>
                ) : (
                  <table className="headers-table">
                    <tbody>
                      {result.response.headers.map(([name, value], index) => (
                        <tr key={`${name}-${index}`}>
                          <th>{name}</th>
                          <td>{value}</td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                )}
              </section>
              <ResponseBody response={result.response} />
            </>
          )}

          <AssertionList assertions={result.assertions} />
        </div>
      )}
    </section>
  );
}
