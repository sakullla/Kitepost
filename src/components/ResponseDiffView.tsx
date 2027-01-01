import { useEffect, useMemo, useRef, useState } from "react";
import { ArrowRight, Columns2, GitCompareArrows, Rows2 } from "lucide-react";

import { formatBytes, statusCodeClass } from "../lib";
import type { ResponseSnapshot } from "../state/workbench";
import { computeTextDiff } from "../utils/textDiff";
import { SelectMenu, type SelectOption } from "./ui/SelectMenu";

interface ResponseDiffViewProps {
  snapshots: ResponseSnapshot[];
}

type DiffLayoutMode = "split" | "inline";

function formatShortTime(ms: number): string {
  try {
    return new Date(ms).toLocaleTimeString("zh-CN", {
      hour: "2-digit",
      minute: "2-digit",
      second: "2-digit",
      hour12: false,
    });
  } catch {
    return "";
  }
}

function formatDelta(diff: number, unit: string): string {
  if (diff === 0) return `无变化`;
  return `${diff > 0 ? "+" : ""}${diff} ${unit}`;
}

export function ResponseDiffView({ snapshots }: ResponseDiffViewProps) {
  const [layout, setLayout] = useState<DiffLayoutMode>("split");
  const [leftId, setLeftId] = useState<string>(() => snapshots[1]?.id ?? snapshots[0]?.id ?? "");
  const [rightId, setRightId] = useState<string>(() => snapshots[0]?.id ?? "");
  const prevLatestIdRef = useRef<string | null>(snapshots[0]?.id ?? null);

  // Auto-advance selections to compare previous vs latest whenever a new response arrives.
  useEffect(() => {
    if (snapshots.length === 0) {
      prevLatestIdRef.current = null;
      setLeftId("");
      setRightId("");
      return;
    }
    const latestId = snapshots[0].id;
    if (latestId !== prevLatestIdRef.current) {
      prevLatestIdRef.current = latestId;
      setRightId(latestId);
      setLeftId(snapshots[1]?.id ?? latestId);
      return;
    }
    setRightId((cur) => (snapshots.some((s) => s.id === cur) ? cur : latestId));
    setLeftId((cur) => (snapshots.some((s) => s.id === cur) ? cur : snapshots[1]?.id ?? latestId));
  }, [snapshots]);

  const leftSnap = useMemo(
    () => snapshots.find((s) => s.id === leftId) ?? snapshots[1] ?? snapshots[0] ?? null,
    [leftId, snapshots],
  );
  const rightSnap = useMemo(
    () => snapshots.find((s) => s.id === rightId) ?? snapshots[0] ?? null,
    [rightId, snapshots],
  );

  const options = useMemo<SelectOption[]>(
    () =>
      snapshots.map((snap, idx) => ({
        value: snap.id,
        label: `#${snap.sequence}${idx === 0 ? "（最新）" : ""} · ${snap.status} · ${snap.durationMs}ms · ${formatBytes(snap.bodyLen)}`,
        description: `${formatShortTime(snap.capturedAtMs)} · ${snap.url}`,
      })),
    [snapshots],
  );

  const diff = useMemo(() => {
    if (!leftSnap || !rightSnap) return null;
    return computeTextDiff(leftSnap.bodyText, rightSnap.bodyText);
  }, [leftSnap, rightSnap]);

  if (snapshots.length < 2) {
    return (
      <section className="response-section response-diff-empty" data-testid="response-diff-empty">
        <GitCompareArrows size={20} strokeWidth={1.6} aria-hidden="true" />
        <p className="muted">
          当前会话已有 {snapshots.length} 次响应快照。再发送一次请求后，即可在此并排或行内对比两次响应的正文、状态码、耗时与体积变化。
        </p>
        <p className="hint">快照仅保留在当前标签页内存中（最多最近 10 次），绝不落盘 history/。</p>
      </section>
    );
  }

  const durationDelta = rightSnap && leftSnap ? rightSnap.durationMs - leftSnap.durationMs : 0;
  const sizeDelta = rightSnap && leftSnap ? rightSnap.bodyLen - leftSnap.bodyLen : 0;
  const statusChanged = Boolean(leftSnap && rightSnap && leftSnap.status !== rightSnap.status);

  return (
    <section
      className="response-section response-diff-section"
      aria-label="会话响应对比"
      data-testid="response-diff-view"
    >
      <div className="diff-controls-bar">
        <div className="diff-selectors">
          <div className="diff-selector-item">
            <span className="diff-selector-label">基准</span>
            <SelectMenu
              ariaLabel="基准响应快照"
              size="sm"
              value={leftSnap?.id ?? ""}
              options={options}
              onChange={setLeftId}
            />
          </div>
          <ArrowRight size={14} strokeWidth={1.8} className="diff-arrow-icon" aria-hidden="true" />
          <div className="diff-selector-item">
            <span className="diff-selector-label">对比</span>
            <SelectMenu
              ariaLabel="对比响应快照"
              size="sm"
              value={rightSnap?.id ?? ""}
              options={options}
              onChange={setRightId}
            />
          </div>
        </div>

        <div className="toggle-group" role="group" aria-label="对比视图模式">
          <button
            type="button"
            className={`toggle-button${layout === "split" ? " active" : ""}`}
            aria-pressed={layout === "split"}
            onClick={() => setLayout("split")}
          >
            <Columns2 size={12} strokeWidth={1.85} aria-hidden="true" />
            并排
          </button>
          <button
            type="button"
            className={`toggle-button${layout === "inline" ? " active" : ""}`}
            aria-pressed={layout === "inline"}
            onClick={() => setLayout("inline")}
          >
            <Rows2 size={12} strokeWidth={1.85} aria-hidden="true" />
            行内
          </button>
        </div>
      </div>

      {leftSnap && rightSnap && diff && (
        <>
          <div className="diff-metrics-bar" data-testid="response-diff-metrics">
            <span className="diff-metric-chip">
              状态：
              <strong className={statusCodeClass(leftSnap.status)}>{leftSnap.status}</strong>
              {statusChanged && (
                <>
                  {" → "}
                  <strong className={statusCodeClass(rightSnap.status)}>{rightSnap.status}</strong>
                </>
              )}
            </span>
            <span className="diff-metric-chip">
              耗时：{leftSnap.durationMs}ms → {rightSnap.durationMs}ms（{formatDelta(durationDelta, "ms")}）
            </span>
            <span className="diff-metric-chip">
              体积：{formatBytes(leftSnap.bodyLen)} → {formatBytes(rightSnap.bodyLen)}（
              {sizeDelta === 0
                ? "无变化"
                : `${sizeDelta > 0 ? "+" : "-"}${formatBytes(Math.abs(sizeDelta))}`}
              ）
            </span>
            <span className="diff-stat-add">+{diff.added} 行</span>
            <span className="diff-stat-remove">-{diff.removed} 行</span>
          </div>

          {diff.truncated && (
            <p className="hint">响应行数较多，已截取前 4000 行进行对比。</p>
          )}

          {diff.added === 0 && diff.removed === 0 ? (
            <div className="diff-identical-banner" data-testid="response-diff-identical">
              两次响应正文内容完全一致。
            </div>
          ) : layout === "split" ? (
            <div className="diff-table-wrap" data-testid="response-diff-split">
              <table className="diff-table diff-table-split">
                <thead>
                  <tr>
                    <th className="diff-lineno-col">#</th>
                    <th>基准（#{leftSnap.sequence}）</th>
                    <th className="diff-lineno-col">#</th>
                    <th>对比（#{rightSnap.sequence}）</th>
                  </tr>
                </thead>
                <tbody>
                  {diff.rows.map((row, idx) => (
                    <tr key={idx}>
                      <td className={`diff-lineno diff-cell-${row.left.kind}`}>
                        {row.left.lineNo ?? ""}
                      </td>
                      <td className={`diff-code diff-cell-${row.left.kind}`}>
                        <span className="diff-marker">
                          {row.left.kind === "remove" ? "-" : " "}
                        </span>
                        <code>{row.left.text}</code>
                      </td>
                      <td className={`diff-lineno diff-cell-${row.right.kind}`}>
                        {row.right.lineNo ?? ""}
                      </td>
                      <td className={`diff-code diff-cell-${row.right.kind}`}>
                        <span className="diff-marker">
                          {row.right.kind === "add" ? "+" : " "}
                        </span>
                        <code>{row.right.text}</code>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          ) : (
            <div className="diff-table-wrap" data-testid="response-diff-inline">
              <table className="diff-table diff-table-inline">
                <thead>
                  <tr>
                    <th className="diff-lineno-col">旧</th>
                    <th className="diff-lineno-col">新</th>
                    <th>差异内容</th>
                  </tr>
                </thead>
                <tbody>
                  {diff.lines.map((line, idx) => (
                    <tr key={idx} className={`diff-row-${line.kind}`}>
                      <td className="diff-lineno">{line.leftLineNo ?? ""}</td>
                      <td className="diff-lineno">{line.rightLineNo ?? ""}</td>
                      <td className="diff-code">
                        <span className="diff-marker">
                          {line.kind === "add" ? "+" : line.kind === "remove" ? "-" : " "}
                        </span>
                        <code>{line.text}</code>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </>
      )}
    </section>
  );
}
