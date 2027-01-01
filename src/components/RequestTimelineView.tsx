import { useEffect, useState } from "react";
import {
  AlertTriangle,
  ArrowRight,
  Check,
  ChevronDown,
  ChevronRight,
  Clock,
  Copy,
  Cookie,
  FileCode2,
  FlaskConical,
  Globe,
  ShieldAlert,
  ShieldCheck,
} from "lucide-react";

import { stageLabel, statusCodeClass } from "../lib";
import type { HttpHopRecord, ProxyMode, RequestResultDto } from "../types";

interface RequestTimelineViewProps {
  result: RequestResultDto;
}

function proxyModeLabel(mode: ProxyMode): string {
  switch (mode) {
    case "system":
      return "系统代理";
    case "direct":
      return "直连";
    case "custom":
      return "自定义代理";
  }
}

/**
 * Formats a strictly redacted plain-text diagnostic summary from the
 * core-redacted RequestTimeline / SentRequestSummary.
 */
export function formatTimelineDiagnosticText(result: RequestResultDto): string {
  const lines: string[] = [];
  lines.push(`# Kitepost 请求时间线诊断摘要（已脱敏）`);
  lines.push(`请求：${result.method} ${result.path || result.name}`);
  lines.push(`结果状态：${result.status} · 总耗时：${result.timeline?.total_duration_ms ?? result.duration_ms} ms`);

  const timeline = result.timeline;
  if (timeline?.error_stage) {
    lines.push(`中断阶段：${stageLabel(timeline.error_stage)}`);
  }

  if (timeline?.pre_script) {
    const pre = timeline.pre_script;
    lines.push("");
    lines.push(
      `[前置脚本] 脚本数=${pre.executed_scripts} 耗时=${pre.duration_ms}ms 错误=${pre.error_count}`,
    );
    if (pre.changed_variable_keys.length > 0) {
      lines.push(`  变更变量键名：${pre.changed_variable_keys.join(", ")}`);
    }
  }

  if (timeline && timeline.hops.length > 0) {
    timeline.hops.forEach((hop, idx) => {
      const hopNo = hop.index >= 1 ? hop.index : idx + 1;
      lines.push("");
      const statusPart =
        hop.status !== undefined && hop.status !== null
          ? `${hop.status} ${hop.status_text ?? ""}`.trim()
          : hop.error
            ? `失败 (${hop.error})`
            : "无响应";
      lines.push(`[第 ${hopNo} 跳] ${hop.method} ${hop.url}`);
      lines.push(
        `  状态：${statusPart} · 耗时：${hop.duration_ms}ms · 代理：${proxyModeLabel(hop.proxy_mode)} · TLS：${
          hop.tls_verification_skipped ? "已跳过证书校验" : "严格校验"
        }`,
      );
      if (hop.redirect_location) {
        lines.push(`  重定向 Location：${hop.redirect_location}`);
      }
      if (hop.attached_cookie_names.length > 0) {
        lines.push(`  自动附加 Cookie：${hop.attached_cookie_names.join(", ")}`);
      }
      if (hop.request_headers.length > 0) {
        lines.push(`  请求头（已脱敏）：`);
        for (const [k, v] of hop.request_headers) {
          lines.push(`    > ${k}: ${v}`);
        }
      }
      if (hop.response_headers.length > 0) {
        lines.push(`  响应头：`);
        for (const [k, v] of hop.response_headers) {
          lines.push(`    < ${k}: ${v}`);
        }
      }
      if (hop.set_cookie_names.length > 0) {
        lines.push(`  Set-Cookie 名称：${hop.set_cookie_names.join(", ")}`);
      }
    });
  } else if (result.sent_request) {
    const sent = result.sent_request;
    lines.push("");
    lines.push(`[实际请求] ${sent.method} ${sent.url}`);
    lines.push(
      `  重定向：${sent.follow_redirects ? "跟随" : "不跟随"} · TLS：${
        sent.tls_verification_skipped ? "已跳过证书校验" : "严格校验"
      }`,
    );
    if (sent.headers.length > 0) {
      lines.push(`  请求头（已脱敏）：`);
      for (const [k, v] of sent.headers) {
        lines.push(`    > ${k}: ${v}`);
      }
    }
  }

  if (timeline?.post_script) {
    const post = timeline.post_script;
    lines.push("");
    lines.push(
      `[响应脚本与断言] 脚本数=${post.executed_scripts} 耗时=${post.duration_ms}ms 断言通过=${post.assertions_passed} 失败=${post.assertions_failed} 错误=${post.error_count}`,
    );
    if (post.changed_variable_keys.length > 0) {
      lines.push(`  变更变量键名：${post.changed_variable_keys.join(", ")}`);
    }
  }

  if (result.error) {
    lines.push("");
    lines.push(`[错误] (${result.error.kind}) ${result.error.message}`);
  }

  return lines.join("\n");
}

function HopCard({
  hop,
  hopNumber,
  totalHops,
  isFinal,
  expanded,
  onToggle,
}: {
  hop: HttpHopRecord;
  hopNumber: number;
  totalHops: number;
  isFinal: boolean;
  expanded: boolean;
  onToggle: () => void;
}) {
  const isRedirect =
    hop.status !== undefined && hop.status !== null && hop.status >= 300 && hop.status < 400;

  return (
    <div
      className={`timeline-step timeline-hop${hop.error ? " has-error" : ""}${isFinal ? " is-final" : ""}`}
      data-testid="timeline-hop"
    >
      <div className="timeline-rail" aria-hidden="true">
        <span className={`timeline-dot${hop.error ? " danger" : isRedirect ? " warn" : " ok"}`} />
        <span className="timeline-line" />
      </div>

      <div className="timeline-card">
        <button
          type="button"
          className="timeline-card-head"
          aria-expanded={expanded}
          onClick={onToggle}
        >
          <span className="timeline-head-left">
            {expanded ? (
              <ChevronDown size={14} strokeWidth={1.85} aria-hidden="true" />
            ) : (
              <ChevronRight size={14} strokeWidth={1.85} aria-hidden="true" />
            )}
            <span className="timeline-hop-badge">
              第 {hopNumber} 跳{totalHops > 1 && isFinal && !isRedirect ? " · 最终" : ""}
            </span>
            <span className={`method-tag method-${hop.method.toLowerCase()}`}>{hop.method}</span>
            <code className="timeline-url">{hop.url}</code>
          </span>

          <span className="timeline-head-right">
            {hop.status !== undefined && hop.status !== null ? (
              <span className={`status-pill ${statusCodeClass(hop.status)}`}>
                {hop.status} {hop.status_text ?? ""}
              </span>
            ) : hop.error ? (
              <span className="badge bad">中断失败</span>
            ) : null}
            <span className="meta-chip">{hop.duration_ms} ms</span>
          </span>
        </button>

        <div className="timeline-card-meta">
          <span className="meta-chip">
            <Globe size={11} strokeWidth={1.85} aria-hidden="true" />
            {proxyModeLabel(hop.proxy_mode)}
          </span>
          {hop.tls_verification_skipped ? (
            <span className="badge warn" data-testid="sent-request-tls-warning">
              <ShieldAlert size={11} strokeWidth={1.9} aria-hidden="true" />
              已跳过 TLS 证书校验
            </span>
          ) : (
            <span className="meta-chip">
              <ShieldCheck size={11} strokeWidth={1.85} aria-hidden="true" />
              严格 TLS 证书校验
            </span>
          )}
          {hop.attached_cookie_names.length > 0 && (
            <span className="meta-chip" title="仅展示 Cookie 名称，不含明文值">
              <Cookie size={11} strokeWidth={1.85} aria-hidden="true" />
              附加 Cookie：{hop.attached_cookie_names.join(", ")}
            </span>
          )}
          {hop.set_cookie_names.length > 0 && (
            <span className="meta-chip">
              Set-Cookie：{hop.set_cookie_names.join(", ")}
            </span>
          )}
        </div>

        {hop.redirect_location && (
          <div className="timeline-redirect-row">
            <ArrowRight size={12} strokeWidth={2} aria-hidden="true" />
            <span>重定向至</span>
            <code>{hop.redirect_location}</code>
          </div>
        )}

        {hop.error && (
          <div className="banner error timeline-hop-error" role="alert">
            {hop.error}
          </div>
        )}

        {expanded && (
          <div className="timeline-hop-details">
            <div className="timeline-detail-block">
              <h5>实际发送请求头（{hop.request_headers.length} · 已脱敏）</h5>
              {hop.request_headers.length === 0 ? (
                <p className="muted">无自定义请求头</p>
              ) : (
                <table className="headers-table">
                  <thead>
                    <tr>
                      <th>名称</th>
                      <th>值（已脱敏）</th>
                    </tr>
                  </thead>
                  <tbody>
                    {hop.request_headers.map(([name, value], idx) => (
                      <tr key={`${name}-${idx}`}>
                        <th>{name}</th>
                        <td>{value}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )}
            </div>

            {hop.response_headers.length > 0 && (
              <div className="timeline-detail-block">
                <h5>响应头（{hop.response_headers.length}）</h5>
                <table className="headers-table">
                  <thead>
                    <tr>
                      <th>名称</th>
                      <th>值</th>
                    </tr>
                  </thead>
                  <tbody>
                    {hop.response_headers.map(([name, value], idx) => (
                      <tr key={`${name}-${idx}`}>
                        <th>{name}</th>
                        <td>{value}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </div>
        )}
      </div>
    </div>
  );
}

export function RequestTimelineView({ result }: RequestTimelineViewProps) {
  const timeline = result.timeline ?? null;
  const hops = timeline?.hops ?? [];
  const [expandedHops, setExpandedHops] = useState<Set<number>>(() => {
    if (hops.length === 0) return new Set();
    const initial = new Set<number>();
    initial.add(hops[hops.length - 1].index);
    for (const h of hops) {
      if (h.error) initial.add(h.index);
    }
    return initial;
  });
  const [copied, setCopied] = useState(false);

  useEffect(() => {
    const next = new Set<number>();
    if (hops.length > 0) {
      next.add(hops[hops.length - 1].index);
      for (const h of hops) {
        if (h.error) next.add(h.index);
      }
    }
    setExpandedHops(next);
  }, [result, hops.length]);

  useEffect(() => {
    if (!copied) return;
    const timer = window.setTimeout(() => setCopied(false), 1800);
    return () => window.clearTimeout(timer);
  }, [copied]);

  const toggleHop = (index: number) => {
    setExpandedHops((prev) => {
      const next = new Set(prev);
      if (next.has(index)) next.delete(index);
      else next.add(index);
      return next;
    });
  };

  const allExpanded = hops.length > 0 && hops.every((h) => expandedHops.has(h.index));

  const toggleAllHops = () => {
    if (allExpanded) {
      setExpandedHops(new Set());
    } else {
      setExpandedHops(new Set(hops.map((h) => h.index)));
    }
  };

  const handleCopySummary = async () => {
    const text = formatTimelineDiagnosticText(result);
    try {
      await navigator.clipboard.writeText(text);
      setCopied(true);
    } catch {
      setCopied(false);
    }
  };

  const hasTimelineData = Boolean(
    timeline && (timeline.pre_script || timeline.hops.length > 0 || timeline.post_script || timeline.error_stage),
  );
  const sent = result.sent_request;

  return (
    <section
      className="response-section timeline-view"
      aria-label="请求时间线"
      data-testid="sent-request-details"
    >
      <div className="timeline-toolbar" data-testid="request-timeline">
        <div className="timeline-summary-chips">
          <span className="meta-chip">
            <Clock size={11} strokeWidth={1.85} aria-hidden="true" />
            总耗时 {timeline?.total_duration_ms ?? result.duration_ms} ms
          </span>
          {hops.length > 0 && <span className="meta-chip">共 {hops.length} 跳</span>}
          {timeline?.error_stage && (
            <span className="badge bad" data-testid="timeline-error-stage">
              <AlertTriangle size={11} strokeWidth={1.9} aria-hidden="true" />
              中断阶段：{stageLabel(timeline.error_stage)}
            </span>
          )}
        </div>

        <div className="button-row">
          {hops.length > 0 && (
            <button
              type="button"
              className="secondary-button small"
              onClick={toggleAllHops}
            >
              {allExpanded ? "全部折叠" : "全部展开"}
            </button>
          )}
          <button
            type="button"
            className="secondary-button small"
            onClick={() => void handleCopySummary()}
          >
            {copied ? (
              <Check size={12} strokeWidth={2.2} aria-hidden="true" />
            ) : (
              <Copy size={12} strokeWidth={1.85} aria-hidden="true" />
            )}
            {copied ? "已复制诊断摘要" : "复制诊断摘要"}
          </button>
        </div>
      </div>

      {hasTimelineData && timeline ? (
        <div className="timeline-list">
          {timeline.pre_script &&
            (timeline.pre_script.executed_scripts > 0 ||
              timeline.pre_script.error_count > 0 ||
              timeline.pre_script.changed_variable_keys.length > 0) && (
              <div className="timeline-step" data-testid="timeline-pre-script">
                <div className="timeline-rail" aria-hidden="true">
                  <span
                    className={`timeline-dot ${timeline.pre_script.error_count > 0 ? "danger" : "accent"}`}
                  />
                  <span className="timeline-line" />
                </div>
                <div className="timeline-card timeline-stage-card">
                  <div className="timeline-stage-head">
                    <span className="timeline-stage-title">
                      <FileCode2 size={13} strokeWidth={1.85} aria-hidden="true" />
                      前置脚本（{timeline.pre_script.executed_scripts} 段）
                    </span>
                    <div className="button-row">
                      {timeline.pre_script.error_count > 0 && (
                        <span className="badge bad">
                          错误 {timeline.pre_script.error_count}
                        </span>
                      )}
                      <span className="meta-chip">{timeline.pre_script.duration_ms} ms</span>
                    </div>
                  </div>
                  {timeline.pre_script.changed_variable_keys.length > 0 && (
                    <p className="hint">
                      变更变量键名（不含明文值）：
                      <code>{timeline.pre_script.changed_variable_keys.join(", ")}</code>
                    </p>
                  )}
                </div>
              </div>
            )}

          {hops.map((hop, idx) => (
            <HopCard
              key={`${hop.index}-${idx}`}
              hop={hop}
              hopNumber={hop.index >= 1 ? hop.index : idx + 1}
              totalHops={hops.length}
              isFinal={idx === hops.length - 1}
              expanded={expandedHops.has(hop.index)}
              onToggle={() => toggleHop(hop.index)}
            />
          ))}

          {hops.length === 0 && !result.request_sent && (
            <div className="timeline-step">
              <div className="timeline-rail" aria-hidden="true">
                <span className="timeline-dot warn" />
              </div>
              <div className="timeline-card timeline-stage-card">
                <p className="muted">
                  请求尚未进入网络传输阶段（可能因缺少变量、路径参数未填写、前置脚本异常或取消而中止）。
                </p>
              </div>
            </div>
          )}

          {timeline.post_script &&
            (timeline.post_script.executed_scripts > 0 ||
              timeline.post_script.assertions_passed > 0 ||
              timeline.post_script.assertions_failed > 0 ||
              timeline.post_script.error_count > 0) && (
              <div className="timeline-step" data-testid="timeline-post-script">
                <div className="timeline-rail" aria-hidden="true">
                  <span
                    className={`timeline-dot ${
                      timeline.post_script.error_count > 0 ||
                      timeline.post_script.assertions_failed > 0
                        ? "danger"
                        : "ok"
                    }`}
                  />
                </div>
                <div className="timeline-card timeline-stage-card">
                  <div className="timeline-stage-head">
                    <span className="timeline-stage-title">
                      <FlaskConical size={13} strokeWidth={1.85} aria-hidden="true" />
                      响应脚本与断言（{timeline.post_script.executed_scripts} 段）
                    </span>
                    <div className="button-row">
                      <span
                        className={`badge ${
                          timeline.post_script.assertions_failed > 0 ? "bad" : "ok"
                        }`}
                      >
                        断言 {timeline.post_script.assertions_passed} 通过 /{" "}
                        {timeline.post_script.assertions_failed} 失败
                      </span>
                      {timeline.post_script.error_count > 0 && (
                        <span className="badge bad">
                          脚本错误 {timeline.post_script.error_count}
                        </span>
                      )}
                      <span className="meta-chip">{timeline.post_script.duration_ms} ms</span>
                    </div>
                  </div>
                  {timeline.post_script.changed_variable_keys.length > 0 && (
                    <p className="hint">
                      变更变量键名（不含明文值）：
                      <code>{timeline.post_script.changed_variable_keys.join(", ")}</code>
                    </p>
                  )}
                </div>
              </div>
            )}
        </div>
      ) : sent ? (
        <div className="sent-request-summary">
          <div className="sent-request-line">
            <span className={`method-tag method-${sent.method.toLowerCase()}`}>{sent.method}</span>
            <code className="sent-request-url">{sent.url}</code>
          </div>
          <div className="button-row">
            <span className="meta-chip">
              {sent.follow_redirects ? "已开启跟随重定向" : "未跟随重定向"}
            </span>
            {sent.tls_verification_skipped ? (
              <span className="badge warn" data-testid="sent-request-tls-warning">
                已跳过 TLS 证书校验
              </span>
            ) : (
              <span className="meta-chip">严格 TLS 证书校验</span>
            )}
          </div>
          <h4>实际发送请求头（{sent.headers.length}）</h4>
          <p className="hint">所有敏感凭据与标记为敏感的字段均已由核心脱敏器处理。</p>
          {sent.headers.length === 0 ? (
            <p className="muted">无自定义请求头</p>
          ) : (
            <table className="headers-table">
              <thead>
                <tr>
                  <th>名称</th>
                  <th>值（已脱敏）</th>
                </tr>
              </thead>
              <tbody>
                {sent.headers.map(([name, value], index) => (
                  <tr key={`${name}-${index}`}>
                    <th>{name}</th>
                    <td>{value}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </div>
      ) : (
        <p className="muted">
          {result.request_sent
            ? "未记录本次实际请求时间线。"
            : "请求尚未发出（可能因缺少变量、前置脚本失败或取消而中止）。"}
        </p>
      )}
    </section>
  );
}
