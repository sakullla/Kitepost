import { formatShortcut } from "../hooks/useShortcuts";
import type { WebDavStatusDto } from "../types";
import type { SidebarTab } from "./Sidebar";
import {
  ArrowDownUp,
  Cloud,
  CloudOff,
  Cookie,
  Globe,
  History,
  Layers,
  Play,
  RefreshCw,
  Settings,
  Terminal,
} from "./ui/Icons";

interface ActivityBarProps {
  activeSidebarTab: SidebarTab;
  sidebarCollapsed: boolean;
  runVisible: boolean;
  cookieCount: number;
  webdavStatus: WebDavStatusDto | null;
  disabled?: boolean;
  onSelectSidebarTab: (tab: SidebarTab) => void;
  onToggleRunDrawer: () => void;
  onOpenCookieManager: () => void;
  onOpenImportExport: () => void;
  onOpenCurlImport: () => void;
  onOpenSync: () => void;
  onOpenSettings: () => void;
}

function webdavTooltip(status: WebDavStatusDto | null): string {
  if (!status || !status.enabled || status.state === "unconfigured") {
    return "WebDAV 同步（未启用 · 本地离线模式）";
  }
  switch (status.state) {
    case "syncing":
      return "WebDAV 同步中…";
    case "synced":
      return status.e2ee_enabled ? "WebDAV 已同步（端到端加密）" : "WebDAV 已同步";
    case "conflict":
      return `WebDAV 存在 ${status.pending_conflicts.length} 项同步冲突`;
    case "error":
      return `WebDAV 同步异常${status.last_error ? `：${status.last_error}` : ""}`;
    default:
      return "WebDAV 同步（待同步）";
  }
}

export function ActivityBar({
  activeSidebarTab,
  sidebarCollapsed,
  runVisible,
  cookieCount,
  webdavStatus,
  disabled = false,
  onSelectSidebarTab,
  onToggleRunDrawer,
  onOpenCookieManager,
  onOpenImportExport,
  onOpenCurlImport,
  onOpenSync,
  onOpenSettings,
}: ActivityBarProps) {
  const navItems: ReadonlyArray<{
    id: SidebarTab;
    label: string;
    title: string;
    icon: typeof Layers;
  }> = [
    { id: "collections", label: "集合", title: "集合与接口", icon: Layers },
    { id: "environments", label: "环境", title: "环境变量管理", icon: Globe },
    { id: "history", label: "历史", title: "请求历史记录", icon: History },
  ];

  const syncState = webdavStatus?.enabled ? webdavStatus.state : "unconfigured";

  return (
    <nav className="activity-bar" aria-label="主功能导航" data-testid="activity-bar">
      <div
        className="activity-bar-group"
        role="tablist"
        aria-label="工作区导航"
        aria-orientation="vertical"
      >
        {navItems.map((item) => {
          const IconComp = item.icon;
          const selected = activeSidebarTab === item.id;
          const visualActive = selected && !sidebarCollapsed;
          return (
            <button
              key={item.id}
              type="button"
              role="tab"
              aria-selected={selected}
              aria-label={item.label}
              title={item.title}
              className={`activity-btn${visualActive ? " active" : ""}`}
              onClick={() => onSelectSidebarTab(item.id)}
            >
              <IconComp size={18} strokeWidth={1.75} aria-hidden="true" />
              <span className="sr-only">{item.label}</span>
            </button>
          );
        })}
      </div>

      <div className="activity-bar-divider" role="separator" />

      <div className="activity-bar-group">
        <button
          type="button"
          className={`activity-btn${runVisible ? " active" : ""}`}
          aria-label="批量运行"
          aria-controls="batch-runner"
          aria-pressed={runVisible}
          title="批量运行集合"
          disabled={disabled}
          onClick={onToggleRunDrawer}
        >
          <Play size={17} strokeWidth={1.75} aria-hidden="true" />
        </button>

        <button
          type="button"
          className="activity-btn"
          aria-label="打开 Cookie 管理器"
          title={cookieCount > 0 ? `Cookie 管理器（${cookieCount}）` : "Cookie 管理器"}
          disabled={disabled}
          onClick={onOpenCookieManager}
        >
          <Cookie size={17} strokeWidth={1.75} aria-hidden="true" />
          {cookieCount > 0 && (
            <span className="activity-badge" aria-hidden="true">
              {cookieCount > 99 ? "99+" : cookieCount}
            </span>
          )}
        </button>

        <button
          type="button"
          className="activity-btn"
          aria-label="导入/导出"
          title="导入 / 导出（Postman / OpenAPI / Insomnia / HAR / Markdown）"
          disabled={disabled}
          onClick={onOpenImportExport}
        >
          <ArrowDownUp size={17} strokeWidth={1.75} aria-hidden="true" />
        </button>

        <button
          type="button"
          className="activity-btn"
          aria-label="导入 cURL"
          title="导入 cURL 命令"
          disabled={disabled}
          onClick={onOpenCurlImport}
        >
          <Terminal size={17} strokeWidth={1.75} aria-hidden="true" />
        </button>
      </div>

      <div className="activity-bar-spacer" />

      <div className="activity-bar-group activity-bar-bottom">
        <button
          type="button"
          className={`activity-btn sync-state-${syncState}`}
          aria-label="WebDAV 同步"
          title={webdavTooltip(webdavStatus)}
          disabled={disabled}
          onClick={onOpenSync}
        >
          {syncState === "syncing" ? (
            <RefreshCw size={17} strokeWidth={1.75} className="spin" aria-hidden="true" />
          ) : syncState === "unconfigured" ? (
            <CloudOff size={17} strokeWidth={1.75} aria-hidden="true" />
          ) : (
            <Cloud size={17} strokeWidth={1.75} aria-hidden="true" />
          )}
          <span
            className={`activity-status-dot status-${syncState}`}
            data-testid="activity-sync-dot"
            aria-hidden="true"
          />
        </button>

        <button
          type="button"
          className="activity-btn"
          aria-label="工作区设置"
          title={`工作区设置 (${formatShortcut("Mod+,")})`}
          onClick={onOpenSettings}
        >
          <Settings size={17} strokeWidth={1.75} aria-hidden="true" />
        </button>
      </div>
    </nav>
  );
}
