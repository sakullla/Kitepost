import { useCallback, useEffect, useMemo, useState } from "react";
import {
  Cloud,
  Copy,
  Eye,
  EyeOff,
  FileText,
  Folder,
  FolderOpen,
  Globe,
  Keyboard,
  Palette,
  RefreshCw,
  Settings as SettingsIcon,
  X,
} from "lucide-react";

import type { Backend } from "../backend";
import { SHORTCUT_DEFINITIONS, formatShortcut } from "../hooks/useShortcuts";
import { errorKindLabel, formatTimestamp, normalizeError } from "../lib";
import {
  THEME_MODES,
  THEME_PRESETS,
  UI_DENSITIES,
  resolveEffectivePreset,
} from "../theme";
import type {
  AppPreferences,
  DataDirInfo,
  KitepostError,
  LogEntry,
  ProxyConfig,
  ProxyMode,
  Settings,
  SplitDirection,
  ThemeMode,
  ThemePreset,
  UiDensity,
  UiPreferences,
  WebDavStatusDto,
} from "../types";
import { Modal } from "./Modal";
import { WebDavSyncPanel } from "./WebDavSyncPanel";
import { SelectMenu, type SelectOption } from "./ui/SelectMenu";

export type SettingsTab =
  | "network"
  | "appearance"
  | "workspace"
  | "sync"
  | "logs"
  | "shortcuts";

export interface WorkspaceSwitchOutcome {
  switched: boolean;
  error: KitepostError | null;
}

interface SettingsModalProps {
  backend: Backend;
  settings: Settings;
  appPrefs: AppPreferences;
  dataDir: string;
  initialTab?: SettingsTab;
  webdavStatus?: WebDavStatusDto | null;
  onSaveSettings: (settings: Settings) => Promise<boolean>;
  onUpdateUiPrefs: (patch: Partial<UiPreferences>, persist?: boolean) => void;
  onSetTheme: (mode: ThemeMode) => void;
  onSetThemePreset?: (preset: ThemePreset) => void;
  onSetDensity?: (density: UiDensity) => void;
  onSetSplitDirection: (direction: SplitDirection) => void;
  onToggleSidebar: () => void;
  onResetLayout: () => void;
  onSwitchWorkspace: (path: string) => Promise<WorkspaceSwitchOutcome>;
  onResetDefaultWorkspace: () => Promise<WorkspaceSwitchOutcome>;
  onOpenCookieManager: () => void;
  onWebDavStatusChanged?: (status: WebDavStatusDto) => void;
  onWorkspaceChanged?: () => Promise<void>;
  onClose: () => void;
}

const DEFAULT_PROXY: ProxyConfig = {
  mode: "system",
  url: "",
  username: "",
  password: "",
  no_proxy: "",
};

const PROXY_MODE_OPTIONS: SelectOption<ProxyMode>[] = [
  { value: "system", label: "跟随系统代理（默认）" },
  { value: "direct", label: "直连（禁用代理）" },
  { value: "custom", label: "自定义代理（HTTP / HTTPS / SOCKS5）" },
];

const FONT_SIZE_OPTIONS: SelectOption[] = [12, 13, 14, 15, 16].map((size) => ({
  value: String(size),
  label: `${size}px`,
}));

const LOG_LEVEL_OPTIONS: SelectOption[] = [
  { value: "all", label: "全部级别" },
  { value: "info", label: "INFO" },
  { value: "warn", label: "WARN" },
  { value: "error", label: "ERROR" },
];

export function SettingsModal({
  backend,
  settings,
  appPrefs,
  dataDir,
  initialTab = "network",
  webdavStatus = null,
  onSaveSettings,
  onUpdateUiPrefs,
  onSetTheme,
  onSetThemePreset,
  onSetDensity,
  onSetSplitDirection,
  onToggleSidebar,
  onResetLayout,
  onSwitchWorkspace,
  onResetDefaultWorkspace,
  onOpenCookieManager,
  onWebDavStatusChanged,
  onWorkspaceChanged,
  onClose,
}: SettingsModalProps) {
  const [activeTab, setActiveTab] = useState<SettingsTab>(initialTab);
  const ui = appPrefs.ui;
  const effectivePreset = resolveEffectivePreset(ui.theme, ui.theme_preset);
  const currentDensity: UiDensity = ui.density ?? "comfortable";

  // Keep activeTab aligned when initialTab changes on reopen.
  useEffect(() => {
    setActiveTab(initialTab);
  }, [initialTab]);

  // Network & Cookie workspace settings draft
  const [timeoutText, setTimeoutText] = useState(
    settings.default_timeout_ms != null ? String(settings.default_timeout_ms) : "",
  );
  const [followRedirects, setFollowRedirects] = useState(settings.follow_redirects ?? true);
  const [maxRedirectsText, setMaxRedirectsText] = useState(
    String(settings.max_redirects ?? 10),
  );
  const [verifyTls, setVerifyTls] = useState(settings.verify_tls ?? true);
  const [proxyMode, setProxyMode] = useState<ProxyMode>(settings.proxy?.mode ?? "system");
  const [proxyUrl, setProxyUrl] = useState(settings.proxy?.url ?? "");
  const [proxyUsername, setProxyUsername] = useState(settings.proxy?.username ?? "");
  const [proxyPassword, setProxyPassword] = useState(settings.proxy?.password ?? "");
  const [showProxyPassword, setShowProxyPassword] = useState(false);
  const [noProxy, setNoProxy] = useState(settings.proxy?.no_proxy ?? "");
  const [autoSendCookies, setAutoSendCookies] = useState(settings.auto_send_cookies ?? true);
  const [autoStoreCookies, setAutoStoreCookies] = useState(settings.auto_store_cookies ?? true);
  const [persistCookies, setPersistCookies] = useState(settings.persist_cookies ?? false);
  const [savingSettings, setSavingSettings] = useState(false);
  const [settingsFeedback, setSettingsFeedback] = useState<{ kind: "info" | "error"; text: string } | null>(null);

  // Workspace directory & switching
  const [dataDirInfo, setDataDirInfo] = useState<DataDirInfo | null>(null);
  const [recentWorkspaces, setRecentWorkspaces] = useState<string[]>(appPrefs.recent_workspaces ?? []);
  const [manualWorkspacePath, setManualWorkspacePath] = useState("");
  const [workspaceBusy, setWorkspaceBusy] = useState(false);
  const [workspaceFeedback, setWorkspaceFeedback] = useState<string | null>(null);
  const [workspaceError, setWorkspaceError] = useState<KitepostError | null>(null);

  // Diagnostic logs
  const [logs, setLogs] = useState<LogEntry[]>([]);
  const [logsLoading, setLogsLoading] = useState(false);
  const [logsError, setLogsError] = useState<string | null>(null);
  const [logLevelFilter, setLogLevelFilter] = useState<string>("all");
  const [logSearch, setLogSearch] = useState("");
  const [logsCopied, setLogsCopied] = useState(false);

  // Sync draft when external settings change (e.g. after switching workspace).
  useEffect(() => {
    setTimeoutText(settings.default_timeout_ms != null ? String(settings.default_timeout_ms) : "");
    setFollowRedirects(settings.follow_redirects ?? true);
    setMaxRedirectsText(String(settings.max_redirects ?? 10));
    setVerifyTls(settings.verify_tls ?? true);
    setProxyMode(settings.proxy?.mode ?? "system");
    setProxyUrl(settings.proxy?.url ?? "");
    setProxyUsername(settings.proxy?.username ?? "");
    setProxyPassword(settings.proxy?.password ?? "");
    setShowProxyPassword(false);
    setNoProxy(settings.proxy?.no_proxy ?? "");
    setAutoSendCookies(settings.auto_send_cookies ?? true);
    setAutoStoreCookies(settings.auto_store_cookies ?? true);
    setPersistCookies(settings.persist_cookies ?? false);
  }, [settings]);

  useEffect(() => {
    setRecentWorkspaces(appPrefs.recent_workspaces ?? []);
  }, [appPrefs.recent_workspaces]);

  useEffect(() => {
    let cancelled = false;
    Promise.allSettled([backend.getDataDir(), backend.listRecentWorkspaces()]).then(
      ([dirOutcome, recentOutcome]) => {
        if (cancelled) return;
        if (dirOutcome.status === "fulfilled") {
          setDataDirInfo(dirOutcome.value);
        }
        if (recentOutcome.status === "fulfilled") {
          setRecentWorkspaces(recentOutcome.value);
        }
      },
    );
    return () => {
      cancelled = true;
    };
  }, [backend, dataDir]);

  const loadLogs = useCallback(async () => {
    setLogsLoading(true);
    setLogsError(null);
    try {
      const entries = await backend.getLogs();
      setLogs(entries);
    } catch (err) {
      setLogsError(normalizeError(err).message);
    } finally {
      setLogsLoading(false);
    }
  }, [backend]);

  useEffect(() => {
    if (activeTab === "logs") {
      void loadLogs();
    }
  }, [activeTab, loadLogs]);

  const handleSaveNetworkSettings = async () => {
    if (savingSettings) return;
    setSettingsFeedback(null);

    let defaultTimeoutMs: number | null = null;
    const trimmedTimeout = timeoutText.trim();
    if (trimmedTimeout !== "") {
      const parsed = Number(trimmedTimeout);
      if (!Number.isFinite(parsed) || parsed <= 0 || !Number.isInteger(parsed)) {
        setSettingsFeedback({ kind: "error", text: "默认超时必须为正整数（毫秒）。" });
        return;
      }
      defaultTimeoutMs = parsed;
    }

    let maxRedirects = 10;
    const trimmedRedirects = maxRedirectsText.trim();
    if (trimmedRedirects !== "") {
      const parsed = Number(trimmedRedirects);
      if (!Number.isFinite(parsed) || parsed < 0 || !Number.isInteger(parsed)) {
        setSettingsFeedback({ kind: "error", text: "最大重定向次数必须为非负整数。" });
        return;
      }
      maxRedirects = parsed;
    }

    if (proxyMode === "custom" && !proxyUrl.trim()) {
      setSettingsFeedback({ kind: "error", text: "自定义代理模式下请填写代理地址（如 http:// 或 socks5://）。" });
      return;
    }

    const proxy: ProxyConfig =
      proxyMode === "custom"
        ? {
            mode: "custom",
            url: proxyUrl.trim() || null,
            username: proxyUsername.trim() || null,
            password: proxyPassword || null,
            no_proxy: noProxy.trim() || null,
          }
        : {
            ...DEFAULT_PROXY,
            mode: proxyMode,
          };

    const nextSettings: Settings = {
      ...settings,
      default_timeout_ms: defaultTimeoutMs,
      follow_redirects: followRedirects,
      max_redirects: maxRedirects,
      verify_tls: verifyTls,
      proxy,
      auto_send_cookies: autoSendCookies,
      auto_store_cookies: autoStoreCookies,
      persist_cookies: persistCookies,
    };

    setSavingSettings(true);
    try {
      const ok = await onSaveSettings(nextSettings);
      if (ok) {
        setSettingsFeedback({ kind: "info", text: "已保存工作区设置。" });
      } else {
        setSettingsFeedback({ kind: "error", text: "保存工作区设置失败，请检查输入。" });
      }
    } finally {
      setSavingSettings(false);
    }
  };

  const handleCopyDataDir = async () => {
    try {
      await navigator.clipboard.writeText(dataDir);
      setWorkspaceFeedback("已复制工作区目录路径");
      setWorkspaceError(null);
    } catch {
      setWorkspaceFeedback("无法访问剪贴板，请手动复制");
    }
  };

  const handleOpenDataDir = async () => {
    setWorkspaceError(null);
    setWorkspaceFeedback(null);
    try {
      const opened = await backend.openDataDir();
      setWorkspaceFeedback(`已在系统文件管理器中打开：${opened}`);
    } catch (err) {
      setWorkspaceError(normalizeError(err));
    }
  };

  const triggerWorkspaceSwitch = async (targetPath: string) => {
    const trimmed = targetPath.trim();
    if (!trimmed || workspaceBusy) return;
    setWorkspaceBusy(true);
    setWorkspaceError(null);
    setWorkspaceFeedback(null);
    try {
      const outcome = await onSwitchWorkspace(trimmed);
      if (outcome.error) {
        setWorkspaceError(outcome.error);
      } else if (outcome.switched) {
        setManualWorkspacePath("");
        setWorkspaceFeedback(`已切换到工作区：${trimmed}`);
      }
    } finally {
      setWorkspaceBusy(false);
    }
  };

  const handlePickWorkspaceFolder = async () => {
    if (workspaceBusy) return;
    setWorkspaceError(null);
    try {
      const picked = await backend.pickFolder({
        title: "选择或新建本地工作区目录",
        start_dir: dataDir || null,
      });
      if (picked) {
        await triggerWorkspaceSwitch(picked);
      }
    } catch (err) {
      setWorkspaceError(normalizeError(err));
    }
  };

  const handleResetDefault = async () => {
    if (workspaceBusy) return;
    setWorkspaceBusy(true);
    setWorkspaceError(null);
    setWorkspaceFeedback(null);
    try {
      const outcome = await onResetDefaultWorkspace();
      if (outcome.error) {
        setWorkspaceError(outcome.error);
      } else if (outcome.switched) {
        setWorkspaceFeedback("已切回默认工作区");
      }
    } finally {
      setWorkspaceBusy(false);
    }
  };

  const filteredLogs = useMemo(() => {
    const term = logSearch.trim().toLowerCase();
    return logs.filter((entry) => {
      if (logLevelFilter !== "all" && entry.level.toLowerCase() !== logLevelFilter) {
        return false;
      }
      if (term && !`${entry.level} ${entry.message}`.toLowerCase().includes(term)) {
        return false;
      }
      return true;
    });
  }, [logLevelFilter, logSearch, logs]);

  const handleCopyLogs = async () => {
    const text = filteredLogs
      .map((entry) => `[${formatTimestamp(entry.timestamp_ms)}] [${entry.level.toUpperCase()}] ${entry.message}`)
      .join("\n");
    try {
      await navigator.clipboard.writeText(text);
      setLogsCopied(true);
      window.setTimeout(() => setLogsCopied(false), 1800);
    } catch {
      setLogsCopied(false);
    }
  };

  const isDefaultWorkspace =
    dataDirInfo && dataDirInfo.data_dir === dataDir && dataDirInfo.is_default !== undefined
      ? dataDirInfo.is_default
      : dataDirInfo?.default_data_dir
        ? dataDir === dataDirInfo.default_data_dir
        : !appPrefs.active_workspace_dir;

  const conflictCount = webdavStatus?.pending_conflicts?.length ?? 0;

  return (
    <Modal label="工作区设置与外观偏好" className="settings-modal wide" onClose={onClose}>
      <div className="modal-header">
        <div className="modal-title-with-icon">
          <SettingsIcon size={16} strokeWidth={1.85} aria-hidden="true" />
          <h2>工作区设置与外观偏好</h2>
        </div>
        <button type="button" className="secondary-button small" onClick={onClose}>
          <X size={13} strokeWidth={1.9} aria-hidden="true" />
          关闭
        </button>
      </div>

      <div className="subtabs settings-tabs" role="tablist" aria-label="设置分类">
        {(
          [
            ["network", "网络与 Cookie", Globe],
            ["appearance", "外观与布局", Palette],
            ["workspace", "本地工作区", Folder],
            ["sync", "同步", Cloud],
            ["logs", "诊断日志", FileText],
            ["shortcuts", "快捷键", Keyboard],
          ] as [SettingsTab, string, typeof Globe][]
        ).map(([id, label, TabIcon]) => (
          <button
            key={id}
            type="button"
            role="tab"
            aria-selected={activeTab === id}
            className={`subtab${activeTab === id ? " active" : ""}`}
            onClick={() => setActiveTab(id)}
          >
            <TabIcon size={13} strokeWidth={1.8} aria-hidden="true" />
            <span>{label}</span>
            {id === "sync" && conflictCount > 0 && (
              <span className="tab-count danger">{conflictCount}</span>
            )}
          </button>
        ))}
      </div>

      <div className="modal-body settings-modal-body" role="tabpanel">
        {activeTab === "network" && (
          <>
            <section className="modal-section">
              <h3>请求超时与重定向</h3>
              <div className="settings-grid">
                <label className="field">
                  <span>工作区默认请求超时（毫秒）</span>
                  <input
                    type="number"
                    min={1}
                    step={100}
                    aria-label="默认请求超时（毫秒）"
                    placeholder="默认 30000（留空使用内置默认）"
                    value={timeoutText}
                    onChange={(event) => setTimeoutText(event.target.value)}
                  />
                </label>
                <label className="field">
                  <span>最大重定向次数</span>
                  <input
                    type="number"
                    min={0}
                    max={50}
                    aria-label="最大重定向次数"
                    disabled={!followRedirects}
                    value={maxRedirectsText}
                    onChange={(event) => setMaxRedirectsText(event.target.value)}
                  />
                </label>
              </div>
              <label className="checkbox-field">
                <input
                  type="checkbox"
                  aria-label="默认自动跟随重定向"
                  checked={followRedirects}
                  onChange={(event) => setFollowRedirects(event.target.checked)}
                />
                默认自动跟随 HTTP 重定向（关闭时直接返回 3xx 与 Location 头）
              </label>
            </section>

            <section className="modal-section">
              <h3>TLS 证书校验</h3>
              <label className="checkbox-field">
                <input
                  type="checkbox"
                  aria-label="默认启用严格 TLS 证书校验"
                  checked={verifyTls}
                  onChange={(event) => setVerifyTls(event.target.checked)}
                />
                默认启用严格 TLS 证书校验（推荐开启）
              </label>
              {!verifyTls && (
                <div className="banner warning" role="status" data-testid="settings-tls-warning">
                  <strong>安全提示：已关闭工作区默认 TLS 证书校验</strong>
                  <p>仅建议在本地自签证书开发调试时使用，切勿在生产环境保持关闭。</p>
                </div>
              )}
            </section>

            <section className="modal-section">
              <h3>代理配置</h3>
              <div className="field">
                <span>代理模式</span>
                <SelectMenu
                  ariaLabel="代理模式"
                  value={proxyMode}
                  options={PROXY_MODE_OPTIONS}
                  onChange={setProxyMode}
                />
              </div>

              {proxyMode === "custom" && (
                <div className="settings-subpanel">
                  <label className="field">
                    <span>代理地址</span>
                    <input
                      type="text"
                      aria-label="代理地址"
                      placeholder="例如 http://127.0.0.1:7890 或 socks5://127.0.0.1:1080"
                      value={proxyUrl}
                      onChange={(event) => setProxyUrl(event.target.value)}
                    />
                  </label>
                  <div className="settings-grid">
                    <label className="field">
                      <span>代理用户名（可选）</span>
                      <input
                        type="text"
                        aria-label="代理用户名"
                        value={proxyUsername}
                        onChange={(event) => setProxyUsername(event.target.value)}
                      />
                    </label>
                    <label className="field">
                      <span>代理密码（可选）</span>
                      <div className="password-field-row">
                        <input
                          type={showProxyPassword ? "text" : "password"}
                          aria-label="代理密码"
                          value={proxyPassword}
                          onChange={(event) => setProxyPassword(event.target.value)}
                        />
                        <button
                          type="button"
                          className="secondary-button small"
                          aria-label={showProxyPassword ? "隐藏代理密码" : "显示代理密码"}
                          onClick={() => setShowProxyPassword((v) => !v)}
                        >
                          {showProxyPassword ? (
                            <EyeOff size={13} strokeWidth={1.85} aria-hidden="true" />
                          ) : (
                            <Eye size={13} strokeWidth={1.85} aria-hidden="true" />
                          )}
                          {showProxyPassword ? "隐藏" : "显示"}
                        </button>
                      </div>
                    </label>
                  </div>
                  <label className="field">
                    <span>绕过代理主机列表（no_proxy，逗号分隔）</span>
                    <input
                      type="text"
                      aria-label="绕过代理主机列表"
                      placeholder="localhost,127.0.0.1,.local"
                      value={noProxy}
                      onChange={(event) => setNoProxy(event.target.value)}
                    />
                  </label>
                  <p className="hint">代理密码由核心脱敏器保护，绝不写入日志、历史与报告。</p>
                </div>
              )}
            </section>

            <section className="modal-section">
              <h3>Cookie 策略</h3>
              <label className="checkbox-field">
                <input
                  type="checkbox"
                  aria-label="默认自动发送 Cookie"
                  checked={autoSendCookies}
                  onChange={(event) => setAutoSendCookies(event.target.checked)}
                />
                自动按域名与路径规则发送 Cookie
              </label>
              <label className="checkbox-field">
                <input
                  type="checkbox"
                  aria-label="默认自动保存响应 Cookie"
                  checked={autoStoreCookies}
                  onChange={(event) => setAutoStoreCookies(event.target.checked)}
                />
                自动保存响应返回的 Set-Cookie
              </label>
              <label className="checkbox-field">
                <input
                  type="checkbox"
                  aria-label="将 Cookie 持久化到本地 cookies.json"
                  checked={persistCookies}
                  onChange={(event) => setPersistCookies(event.target.checked)}
                />
                持久化 Cookie 到当前工作区 cookies.json（默认仅保存在内存会话）
              </label>
              <div className="button-row">
                <button
                  type="button"
                  className="secondary-button small"
                  onClick={() => {
                    onClose();
                    onOpenCookieManager();
                  }}
                >
                  打开 Cookie 管理器
                </button>
              </div>
            </section>

            {settingsFeedback && (
              <div
                className={`banner ${settingsFeedback.kind === "error" ? "error" : "success"}`}
                role={settingsFeedback.kind === "error" ? "alert" : "status"}
                data-testid="settings-save-feedback"
              >
                {settingsFeedback.text}
              </div>
            )}

            <div className="button-row">
              <button
                type="button"
                className="primary-button"
                disabled={savingSettings}
                onClick={() => void handleSaveNetworkSettings()}
              >
                {savingSettings ? "正在保存…" : "保存工作区设置"}
              </button>
            </div>
          </>
        )}

        {activeTab === "appearance" && (
          <>
            <section className="modal-section">
              <h3>主题模式</h3>
              <div className="segmented-control" role="radiogroup" aria-label="主题模式">
                {THEME_MODES.map((item) => (
                  <button
                    key={item.id}
                    type="button"
                    role="radio"
                    aria-checked={ui.theme === item.id}
                    className={`segmented-option${ui.theme === item.id ? " active" : ""}`}
                    onClick={() => onSetTheme(item.id)}
                  >
                    {item.label}
                  </button>
                ))}
              </div>
            </section>

            <section className="modal-section">
              <h3>精选配色方案</h3>
              <div className="theme-preset-grid" role="radiogroup" aria-label="精选配色方案">
                {THEME_PRESETS.map((preset) => {
                  const selected = effectivePreset === preset.id;
                  return (
                    <button
                      key={preset.id}
                      type="button"
                      role="radio"
                      aria-checked={selected}
                      className={`theme-preset-card${selected ? " active" : ""}`}
                      onClick={() => {
                        if (onSetThemePreset) onSetThemePreset(preset.id);
                        else onUpdateUiPrefs({ theme: preset.colorScheme, theme_preset: preset.id }, true);
                      }}
                    >
                      <span className="theme-swatch-group" aria-hidden="true">
                        {preset.swatches.map((hex, i) => (
                          <span
                            key={i}
                            className="theme-swatch-dot"
                            style={{ backgroundColor: hex }}
                          />
                        ))}
                      </span>
                      <span className="theme-preset-meta">
                        <strong>{preset.label}</strong>
                        <span className="hint">{preset.description}</span>
                      </span>
                    </button>
                  );
                })}
              </div>
            </section>

            <section className="modal-section">
              <h3>界面密度</h3>
              <div className="segmented-control" role="radiogroup" aria-label="界面密度">
                {UI_DENSITIES.map((item) => (
                  <button
                    key={item.id}
                    type="button"
                    role="radio"
                    aria-checked={currentDensity === item.id}
                    className={`segmented-option${currentDensity === item.id ? " active" : ""}`}
                    onClick={() => {
                      if (onSetDensity) onSetDensity(item.id);
                      else onUpdateUiPrefs({ density: item.id }, true);
                    }}
                  >
                    {item.label}
                  </button>
                ))}
              </div>
            </section>

            <section className="modal-section">
              <h3>工作区布局</h3>
              <div className="button-row">
                <div className="segmented-control" role="radiogroup" aria-label="分栏布局方向">
                  <button
                    type="button"
                    role="radio"
                    aria-checked={ui.split_direction === "horizontal"}
                    className={`segmented-option${ui.split_direction === "horizontal" ? " active" : ""}`}
                    onClick={() => onSetSplitDirection("horizontal")}
                  >
                    左右分栏
                  </button>
                  <button
                    type="button"
                    role="radio"
                    aria-checked={ui.split_direction === "vertical"}
                    className={`segmented-option${ui.split_direction === "vertical" ? " active" : ""}`}
                    onClick={() => onSetSplitDirection("vertical")}
                  >
                    上下分栏
                  </button>
                </div>
                <button type="button" className="secondary-button small" onClick={onToggleSidebar}>
                  {ui.sidebar_collapsed ? "展开侧栏" : "折叠侧栏"}
                </button>
                <button type="button" className="secondary-button small" onClick={onResetLayout}>
                  重置布局
                </button>
              </div>
              <p className="hint">
                当前侧栏宽度：{ui.sidebar_width}px · 分栏比例：{Math.round(ui.split_ratio * 100)}%
              </p>
            </section>

            <section className="modal-section">
              <h3>编辑器与响应显示</h3>
              <label className="checkbox-field">
                <input
                  type="checkbox"
                  aria-label="响应正文默认自动换行"
                  checked={ui.response_wrap}
                  onChange={(event) => onUpdateUiPrefs({ response_wrap: event.target.checked }, true)}
                />
                响应正文默认开启自动换行
              </label>
              <div className="field narrow-field">
                <span>编辑器字号（px）</span>
                <SelectMenu
                  ariaLabel="编辑器字号"
                  value={String(ui.editor_font_size)}
                  options={FONT_SIZE_OPTIONS}
                  onChange={(next) => onUpdateUiPrefs({ editor_font_size: Number(next) }, true)}
                />
              </div>
            </section>
          </>
        )}

        {activeTab === "workspace" && (
          <>
            <section className="modal-section">
              <h3>当前本地工作区目录</h3>
              <div className="workspace-current-row">
                <span className={`badge ${isDefaultWorkspace ? "neutral" : "ok"}`}>
                  {isDefaultWorkspace ? "默认工作区" : "自定义本地工作区"}
                </span>
              </div>
              <code className="path-code" data-testid="workspace-data-dir">
                {dataDir || "未加载"}
              </code>
              <div className="button-row">
                <button
                  type="button"
                  className="secondary-button small"
                  onClick={() => void handleCopyDataDir()}
                >
                  <Copy size={12} strokeWidth={1.85} aria-hidden="true" />
                  复制目录路径
                </button>
                <button
                  type="button"
                  className="secondary-button small"
                  onClick={() => void handleOpenDataDir()}
                >
                  <FolderOpen size={12} strokeWidth={1.85} aria-hidden="true" />
                  在文件管理器中打开
                </button>
                <button
                  type="button"
                  className="primary-button small"
                  disabled={workspaceBusy}
                  onClick={() => void handlePickWorkspaceFolder()}
                >
                  打开本地目录作为工作区
                </button>
                <button
                  type="button"
                  className="secondary-button small"
                  disabled={workspaceBusy || isDefaultWorkspace}
                  onClick={() => void handleResetDefault()}
                >
                  切回默认工作区
                </button>
              </div>
              <p className="hint">
                兼容现有 collections/、environments/、history/ 与 settings.json 格式，可直接与 CLI <code>kitepost run --workspace</code> 共用。最近工作区与界面偏好保存在应用级目录，不会污染项目工作区。
              </p>
            </section>

            <section className="modal-section">
              <h3>切换到指定路径（或新建目录）</h3>
              <form
                className="workspace-path-form"
                onSubmit={(event) => {
                  event.preventDefault();
                  void triggerWorkspaceSwitch(manualWorkspacePath);
                }}
              >
                <input
                  type="text"
                  aria-label="工作区目录路径"
                  placeholder="输入本地工作区目录路径，例如 ./api-workspace"
                  value={manualWorkspacePath}
                  onChange={(event) => setManualWorkspacePath(event.target.value)}
                />
                <button
                  type="submit"
                  className="secondary-button small"
                  disabled={workspaceBusy || !manualWorkspacePath.trim()}
                >
                  切换工作区
                </button>
              </form>
            </section>

            {workspaceFeedback && (
              <div className="banner success" role="status" data-testid="workspace-switch-status">
                {workspaceFeedback}
              </div>
            )}

            {workspaceError && (
              <div className="banner error" role="alert" data-testid="workspace-switch-error">
                <strong>{errorKindLabel(workspaceError)}</strong>
                <p>{workspaceError.message}</p>
                {workspaceError.path && <p className="hint">路径：{workspaceError.path}</p>}
              </div>
            )}

            <section className="modal-section">
              <h3>最近工作区</h3>
              {recentWorkspaces.length === 0 ? (
                <p className="muted">暂无最近打开的本地工作区记录。</p>
              ) : (
                <ul className="recent-workspace-list" data-testid="recent-workspace-list">
                  {recentWorkspaces.map((path) => {
                    const isCurrent = path === dataDir;
                    return (
                      <li key={path} className="recent-workspace-item">
                        <code className="recent-workspace-path">{path}</code>
                        <button
                          type="button"
                          className="secondary-button small"
                          disabled={workspaceBusy || isCurrent}
                          aria-label={`切换到工作区 ${path}`}
                          onClick={() => void triggerWorkspaceSwitch(path)}
                        >
                          {isCurrent ? "当前" : "切换"}
                        </button>
                      </li>
                    );
                  })}
                </ul>
              )}
            </section>
          </>
        )}

        {activeTab === "sync" && (
          <WebDavSyncPanel
            backend={backend}
            dataDir={dataDir}
            onStatusChanged={onWebDavStatusChanged}
            onWorkspaceChanged={onWorkspaceChanged}
          />
        )}

        {activeTab === "logs" && (
          <section className="modal-section">
            <div className="section-head">
              <h3>诊断日志（已脱敏）</h3>
              <div className="button-row">
                <button
                  type="button"
                  className="secondary-button small"
                  disabled={logsLoading}
                  onClick={() => void loadLogs()}
                >
                  <RefreshCw size={12} strokeWidth={1.85} className={logsLoading ? "spin" : ""} aria-hidden="true" />
                  {logsLoading ? "刷新中…" : "刷新日志"}
                </button>
                <button
                  type="button"
                  className="secondary-button small"
                  disabled={filteredLogs.length === 0}
                  onClick={() => void handleCopyLogs()}
                >
                  <Copy size={12} strokeWidth={1.85} aria-hidden="true" />
                  {logsCopied ? "已复制" : "复制日志"}
                </button>
              </div>
            </div>
            <p className="hint">日志由核心脱敏器处理，不含敏感变量、代理密码或 Cookie 明文。</p>
            <div className="logs-filter-row">
              <div className="logs-level-select">
                <SelectMenu
                  ariaLabel="日志级别筛选"
                  size="sm"
                  value={logLevelFilter}
                  options={LOG_LEVEL_OPTIONS}
                  onChange={setLogLevelFilter}
                />
              </div>
              <input
                type="search"
                aria-label="搜索诊断日志"
                placeholder="搜索日志内容…"
                value={logSearch}
                onChange={(event) => setLogSearch(event.target.value)}
              />
            </div>

            {logsError && (
              <div className="banner error" role="alert">
                {logsError}
              </div>
            )}

            {logsLoading ? (
              <p className="muted">正在读取诊断日志…</p>
            ) : filteredLogs.length === 0 ? (
              <p className="muted">暂无匹配的诊断日志。</p>
            ) : (
              <ul className="diagnostic-log-list" data-testid="diagnostic-log-list">
                {filteredLogs.map((entry, index) => (
                  <li
                    key={`${entry.timestamp_ms}-${index}`}
                    className={`log-item level-${entry.level.toLowerCase()}`}
                  >
                    <span className="log-time">{formatTimestamp(entry.timestamp_ms)}</span>
                    <span
                      className={`badge ${
                        entry.level.toLowerCase() === "error"
                          ? "bad"
                          : entry.level.toLowerCase() === "warn"
                            ? "warn"
                            : "neutral"
                      }`}
                    >
                      {entry.level.toUpperCase()}
                    </span>
                    <span className="log-message">{entry.message}</span>
                  </li>
                ))}
              </ul>
            )}
          </section>
        )}

        {activeTab === "shortcuts" && (
          <section className="modal-section">
            <h3>快捷键一览</h3>
            <ul className="shortcut-cheatsheet">
              {SHORTCUT_DEFINITIONS.map((item) => (
                <li key={item.id}>
                  <span>{item.label}</span>
                  <kbd className="shortcut-kbd">{formatShortcut(item.spec)}</kbd>
                </li>
              ))}
            </ul>
          </section>
        )}
      </div>

      <div className="modal-footer">
        <span className="hint">Kitepost · 本地优先、默认离线、敏感脱敏</span>
        <button type="button" className="secondary-button small" onClick={onClose}>
          完成
        </button>
      </div>
    </Modal>
  );
}
