import { formatShortcut } from "../hooks/useShortcuts";
import { formatTimestamp, statusCodeClass } from "../lib";
import type { HistoryEntry } from "../types";
import {
  BrandLogo,
  Clock,
  FilePlus2,
  FileUp,
  Keyboard,
  Search,
  Terminal,
} from "./ui/Icons";

interface WelcomeCanvasProps {
  hasWorkspaceItems: boolean;
  recentHistory: HistoryEntry[];
  showRecent: boolean;
  disabled?: boolean;
  onNewRequest: () => void;
  onOpenCurlImport: () => void;
  onOpenImportExport: () => void;
  onOpenCommandPalette: () => void;
  onOpenHistory: (entry: HistoryEntry) => void;
}

const FEATURED_SHORTCUTS: ReadonlyArray<{ label: string; spec: string }> = [
  { label: "命令面板", spec: "Mod+K" },
  { label: "新建请求", spec: "Mod+N" },
  { label: "发送 / 取消", spec: "Mod+Enter" },
  { label: "保存当前项", spec: "Mod+S" },
  { label: "关闭标签页", spec: "Mod+W" },
  { label: "折叠侧栏", spec: "Mod+B" },
  { label: "切换分栏", spec: "Mod+\\" },
  { label: "工作区设置", spec: "Mod+," },
];

export function WelcomeCanvas({
  hasWorkspaceItems,
  recentHistory,
  showRecent,
  disabled = false,
  onNewRequest,
  onOpenCurlImport,
  onOpenImportExport,
  onOpenCommandPalette,
  onOpenHistory,
}: WelcomeCanvasProps) {
  return (
    <div className="welcome-scroll" data-testid="welcome-canvas">
      <div className="welcome-canvas">
        <div className="welcome-hero">
          <div className="welcome-brand-badge">
            <BrandLogo size={28} />
          </div>
          <h2>{hasWorkspaceItems ? "开始今天的 HTTP 调试" : "欢迎使用 Kitepost"}</h2>
          <p className="welcome-subtitle">
            本地优先、免登录的现代 HTTP/HTTPS 调试工坊。选择一个快捷入口开始，或按{" "}
            <kbd className="shortcut-kbd">{formatShortcut("Mod+K")}</kbd> 立即检索工作区。
          </p>
        </div>

        <div className="welcome-action-grid">
          <button
            type="button"
            className="welcome-action-card primary"
            disabled={disabled}
            onClick={onNewRequest}
          >
            <span className="welcome-card-icon accent">
              <FilePlus2 size={18} strokeWidth={1.75} aria-hidden="true" />
            </span>
            <span className="welcome-card-body">
              <span className="welcome-card-title">
                新建临时请求
                <kbd className="shortcut-kbd">{formatShortcut("Mod+N")}</kbd>
              </span>
              <span className="welcome-card-desc">直接输入 URL 试发接口，随时保存到集合</span>
            </span>
          </button>

          <button
            type="button"
            className="welcome-action-card"
            disabled={disabled}
            onClick={onOpenCurlImport}
          >
            <span className="welcome-card-icon">
              <Terminal size={18} strokeWidth={1.75} aria-hidden="true" />
            </span>
            <span className="welcome-card-body">
              <span className="welcome-card-title">粘贴 cURL 命令</span>
              <span className="welcome-card-desc">从浏览器或终端快速解析方法、头与请求体</span>
            </span>
          </button>

          <button
            type="button"
            className="welcome-action-card"
            disabled={disabled}
            onClick={onOpenImportExport}
          >
            <span className="welcome-card-icon">
              <FileUp size={18} strokeWidth={1.75} aria-hidden="true" />
            </span>
            <span className="welcome-card-body">
              <span className="welcome-card-title">导入 API 集合</span>
              <span className="welcome-card-desc">支持 Postman、OpenAPI、Insomnia 与 HAR</span>
            </span>
          </button>
        </div>

        <div className="welcome-command-row">
          <button
            type="button"
            className="secondary-button welcome-palette-btn"
            disabled={disabled}
            onClick={onOpenCommandPalette}
          >
            <Search size={14} strokeWidth={1.85} aria-hidden="true" />
            命令面板
            <kbd className="shortcut-kbd">{formatShortcut("Mod+K")}</kbd>
          </button>
        </div>

        <div className="welcome-lower-grid">
          {showRecent && recentHistory.length > 0 && (
            <section className="welcome-panel recent-requests" aria-label="最近请求">
              <div className="welcome-panel-head">
                <Clock size={14} strokeWidth={1.8} aria-hidden="true" />
                <h3>最近请求</h3>
                <span className="welcome-panel-note">点击打开草稿，不自动发送</span>
              </div>
              <div className="welcome-recent-list">
                {recentHistory.slice(0, 5).map((entry) => (
                  <button
                    key={entry.id}
                    type="button"
                    className="welcome-recent-item"
                    onClick={() => onOpenHistory(entry)}
                  >
                    <span className={`method-tag method-${entry.request.method.toLowerCase()}`}>
                      {entry.request.method}
                    </span>
                    <span className="welcome-recent-path" title={entry.request_path}>
                      {entry.request_path}
                    </span>
                    {entry.status_code != null && (
                      <span className={`status-mini ${statusCodeClass(entry.status_code)}`}>
                        {entry.status_code}
                      </span>
                    )}
                    <span className="welcome-recent-time">
                      {formatTimestamp(entry.sent_at_ms)}
                    </span>
                  </button>
                ))}
              </div>
            </section>
          )}

          <section className="welcome-panel welcome-shortcuts-panel" aria-label="常用快捷键">
            <div className="welcome-panel-head">
              <Keyboard size={14} strokeWidth={1.8} aria-hidden="true" />
              <h3>常用快捷键</h3>
            </div>
            <div className="welcome-shortcuts-grid">
              {FEATURED_SHORTCUTS.map((item) => (
                <div key={item.spec} className="welcome-shortcut-row">
                  <span>{item.label}</span>
                  <kbd className="shortcut-kbd">{formatShortcut(item.spec)}</kbd>
                </div>
              ))}
            </div>
          </section>
        </div>
      </div>
    </div>
  );
}
