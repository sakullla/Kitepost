import { formatShortcut } from "../hooks/useShortcuts";
import { workspaceDisplayName } from "../lib";
import {
  THEME_PRESETS,
  densityLabel,
  resolveEffectivePreset,
  themeModeLabel,
  themePresetLabel,
} from "../theme";
import type {
  SplitDirection,
  ThemeMode,
  ThemePreset,
  UiDensity,
  WebDavStatusDto,
} from "../types";
import {
  AlertTriangle,
  Cloud,
  Columns2,
  Cookie,
  Folder,
  Keyboard,
  Monitor,
  Moon,
  Palette,
  PanelLeftClose,
  PanelLeftOpen,
  RefreshCw,
  Rows2,
  SlidersHorizontal,
  Sun,
  WifiOff,
} from "./ui/Icons";
import { PopoverMenu, type PopoverMenuEntry } from "./ui/PopoverMenu";

interface StatusBarProps {
  dataDir: string;
  cookieCount: number;
  webdavStatus: WebDavStatusDto | null;
  sidebarCollapsed: boolean;
  splitDirection: SplitDirection;
  themeMode: ThemeMode;
  themePreset: ThemePreset;
  density: UiDensity;
  onOpenWorkspace: () => void;
  onOpenSync: () => void;
  onOpenCookieManager: () => void;
  onToggleSidebar: () => void;
  onToggleSplitDirection: () => void;
  onToggleDensity: () => void;
  onCycleThemeMode: () => void;
  onSelectThemePreset: (preset: ThemePreset) => void;
  onOpenShortcuts: () => void;
}

function formatSyncShortTime(ms?: number | null): string {
  if (!ms) return "";
  try {
    return new Date(ms).toLocaleTimeString("zh-CN", {
      hour: "2-digit",
      minute: "2-digit",
      hour12: false,
    });
  } catch {
    return "";
  }
}

export function StatusBar({
  dataDir,
  cookieCount,
  webdavStatus,
  sidebarCollapsed,
  splitDirection,
  themeMode,
  themePreset,
  density,
  onOpenWorkspace,
  onOpenSync,
  onOpenCookieManager,
  onToggleSidebar,
  onToggleSplitDirection,
  onToggleDensity,
  onCycleThemeMode,
  onSelectThemePreset,
  onOpenShortcuts,
}: StatusBarProps) {
  const effectivePreset = resolveEffectivePreset(themeMode, themePreset);
  const syncState = webdavStatus?.enabled ? webdavStatus.state : "unconfigured";

  const syncLabel = (() => {
    if (!webdavStatus || !webdavStatus.enabled || syncState === "unconfigured") {
      return "本地离线";
    }
    switch (syncState) {
      case "syncing":
        return "同步中…";
      case "synced": {
        const t = formatSyncShortTime(webdavStatus.last_synced_at_ms);
        return t ? `已同步 ${t}` : "已同步";
      }
      case "conflict":
        return `同步冲突 (${webdavStatus.pending_conflicts.length})`;
      case "error":
        return "同步失败";
      default:
        return "WebDAV 就绪";
    }
  })();

  const themeMenuEntries: PopoverMenuEntry[] = THEME_PRESETS.map((preset) => ({
    id: `preset:${preset.id}`,
    label: preset.label,
    swatches: preset.swatches,
    checked: effectivePreset === preset.id,
    onSelect: () => onSelectThemePreset(preset.id),
  }));

  const ThemeModeIcon = themeMode === "light" ? Sun : themeMode === "dark" ? Moon : Monitor;

  return (
    <footer className="status-bar" aria-label="状态栏" data-testid="app-statusbar">
      <div className="status-bar-left">
        <button
          type="button"
          className="status-item"
          title={dataDir || "当前本地工作区"}
          aria-label="当前工作区"
          onClick={onOpenWorkspace}
        >
          <Folder size={12} strokeWidth={1.85} aria-hidden="true" />
          <span className="status-item-truncate">
            {dataDir ? workspaceDisplayName(dataDir) : "本地工作区"}
          </span>
        </button>

        <span className="status-sep" aria-hidden="true" />

        <button
          type="button"
          className={`status-item status-sync-${syncState}`}
          data-testid="statusbar-sync"
          title="查看离线与 WebDAV 同步状态"
          onClick={onOpenSync}
        >
          {syncState === "syncing" ? (
            <RefreshCw size={12} strokeWidth={1.85} className="spin" aria-hidden="true" />
          ) : syncState === "conflict" || syncState === "error" ? (
            <AlertTriangle size={12} strokeWidth={1.85} aria-hidden="true" />
          ) : syncState === "unconfigured" ? (
            <WifiOff size={12} strokeWidth={1.85} aria-hidden="true" />
          ) : (
            <Cloud size={12} strokeWidth={1.85} aria-hidden="true" />
          )}
          <span>{syncLabel}</span>
        </button>

        <span className="status-sep" aria-hidden="true" />

        <button
          type="button"
          className="status-item"
          data-testid="statusbar-cookies"
          aria-label={`Cookie 数量：${cookieCount}`}
          title="管理工作区 Cookie"
          onClick={onOpenCookieManager}
        >
          <Cookie size={12} strokeWidth={1.85} aria-hidden="true" />
          <span>Cookie {cookieCount}</span>
        </button>
      </div>

      <div className="status-bar-right">
        <button
          type="button"
          className="status-item"
          aria-label={sidebarCollapsed ? "展开侧栏" : "折叠侧栏"}
          aria-pressed={!sidebarCollapsed}
          title={`${sidebarCollapsed ? "展开侧栏" : "折叠侧栏"} (${formatShortcut("Mod+B")})`}
          onClick={onToggleSidebar}
        >
          {sidebarCollapsed ? (
            <PanelLeftOpen size={12} strokeWidth={1.85} aria-hidden="true" />
          ) : (
            <PanelLeftClose size={12} strokeWidth={1.85} aria-hidden="true" />
          )}
          <span>侧栏</span>
        </button>

        <button
          type="button"
          className="status-item"
          data-testid="statusbar-split-toggle"
          aria-label={splitDirection === "horizontal" ? "切换分栏为上下" : "切换分栏为左右"}
          title={`切换分栏布局 (${formatShortcut("Mod+\\")})`}
          onClick={onToggleSplitDirection}
        >
          {splitDirection === "horizontal" ? (
            <Columns2 size={12} strokeWidth={1.85} aria-hidden="true" />
          ) : (
            <Rows2 size={12} strokeWidth={1.85} aria-hidden="true" />
          )}
          <span>{splitDirection === "horizontal" ? "左右" : "上下"}</span>
        </button>

        <button
          type="button"
          className="status-item"
          data-testid="density-toggle"
          aria-label={`切换界面密度（当前：${densityLabel(density)}）`}
          title={`界面密度：${densityLabel(density)}（点击切换）`}
          onClick={onToggleDensity}
        >
          <SlidersHorizontal size={12} strokeWidth={1.85} aria-hidden="true" />
          <span>{densityLabel(density)}</span>
        </button>

        <button
          type="button"
          className="status-item"
          data-testid="theme-toggle"
          aria-label={`切换主题（当前：${themeModeLabel(themeMode)}）`}
          title={`主题模式：${themeModeLabel(themeMode)}（点击循环切换）`}
          onClick={onCycleThemeMode}
        >
          <ThemeModeIcon size={12} strokeWidth={1.85} aria-hidden="true" />
          <span>{themeModeLabel(themeMode)}</span>
        </button>

        <PopoverMenu
          ariaLabel="选择配色主题"
          menuLabel="配色主题方案"
          title="切换配色主题方案"
          triggerClassName="status-item"
          align="right"
          placement="top"
          dataTestId="theme-preset-trigger"
          triggerContent={
            <>
              <Palette size={12} strokeWidth={1.85} aria-hidden="true" />
              <span>{themePresetLabel(effectivePreset)}</span>
            </>
          }
          entries={themeMenuEntries}
        />

        <button
          type="button"
          className="status-item"
          aria-label="快捷键速查"
          title="查看全部快捷键"
          onClick={onOpenShortcuts}
        >
          <Keyboard size={12} strokeWidth={1.85} aria-hidden="true" />
        </button>
      </div>
    </footer>
  );
}
