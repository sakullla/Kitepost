import { useCallback, useEffect, useRef, useState } from "react";
import {
  AlertTriangle,
  ArrowDownToLine,
  ArrowUpFromLine,
  CheckCircle2,
  Cloud,
  CloudOff,
  Eye,
  EyeOff,
  Lock,
  PlugZap,
  RefreshCw,
  ShieldCheck,
  Trash2,
} from "lucide-react";

import type { Backend } from "../backend";
import { errorKindLabel, formatTimestamp, normalizeError } from "../lib";
import type {
  ConflictResolution,
  ConflictResolutionChoice,
  KitepostError,
  SyncConflict,
  SyncConflictKind,
  SyncMode,
  SyncOutcome,
  WebDavConfig,
  WebDavConfigDto,
  WebDavStatusDto,
  WebDavTestResult,
} from "../types";

interface WebDavSyncPanelProps {
  backend: Backend;
  dataDir: string;
  onStatusChanged?: (status: WebDavStatusDto) => void;
  onWorkspaceChanged?: () => Promise<void>;
}

const DEFAULT_CONFIG: WebDavConfig = {
  enabled: false,
  remote_url: "",
  remote_path: "/kitepost",
  username: "",
  e2ee_enabled: true,
  allow_plaintext_secrets: false,
  auto_sync_on_start: false,
  auto_sync_on_save: false,
};

function conflictKindLabel(kind: SyncConflictKind): string {
  switch (kind) {
    case "modify_modify":
      return "双方并发修改";
    case "modify_delete":
      return "本地修改 · 远端已删除";
    case "delete_modify":
      return "本地已删除 · 远端修改";
  }
}

function statusStateLabel(status: WebDavStatusDto | null): string {
  if (!status || !status.enabled || status.state === "unconfigured") {
    return "未启用（100% 本地离线）";
  }
  switch (status.state) {
    case "idle":
      return "已配置 · 待首次同步";
    case "syncing":
      return "正在同步…";
    case "synced":
      return status.last_synced_at_ms
        ? `已同步（${formatTimestamp(status.last_synced_at_ms)}）`
        : "已同步";
    case "conflict":
      return `存在 ${status.pending_conflicts.length} 项同步冲突待裁决`;
    case "error":
      return "同步失败";
  }
}

export function WebDavSyncPanel({
  backend,
  dataDir,
  onStatusChanged,
  onWorkspaceChanged,
}: WebDavSyncPanelProps) {
  const [loading, setLoading] = useState(true);
  const [configDto, setConfigDto] = useState<WebDavConfigDto | null>(null);
  const [status, setStatus] = useState<WebDavStatusDto | null>(null);

  // Editable draft fields
  const [enabled, setEnabled] = useState(false);
  const [remoteUrl, setRemoteUrl] = useState("");
  const [remotePath, setRemotePath] = useState("/kitepost");
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [showPassword, setShowPassword] = useState(false);
  const [e2eeEnabled, setE2eeEnabled] = useState(true);
  const [e2eePassphrase, setE2eePassphrase] = useState("");
  const [showPassphrase, setShowPassphrase] = useState(false);
  const [allowPlaintextSecrets, setAllowPlaintextSecrets] = useState(false);
  const [sessionOnly, setSessionOnly] = useState(false);
  const [autoSyncOnStart, setAutoSyncOnStart] = useState(false);
  const [autoSyncOnSave, setAutoSyncOnSave] = useState(false);

  const [saving, setSaving] = useState(false);
  const [testing, setTesting] = useState(false);
  const [syncing, setSyncing] = useState(false);
  const [resolving, setResolving] = useState(false);

  const [saveFeedback, setSaveFeedback] = useState<{ kind: "info" | "error"; text: string } | null>(null);
  const [testResult, setTestResult] = useState<WebDavTestResult | null>(null);
  const [testError, setTestError] = useState<KitepostError | null>(null);
  const [syncOutcome, setSyncOutcome] = useState<SyncOutcome | null>(null);
  const [syncError, setSyncError] = useState<KitepostError | null>(null);

  const [conflictChoices, setConflictChoices] = useState<Record<string, ConflictResolutionChoice>>({});
  const onStatusChangedRef = useRef(onStatusChanged);
  onStatusChangedRef.current = onStatusChanged;

  const applyConfigDto = useCallback((dto: WebDavConfigDto) => {
    setConfigDto(dto);
    setEnabled(dto.enabled);
    setRemoteUrl(dto.remote_url);
    setRemotePath(dto.remote_path || "/kitepost");
    setUsername(dto.username);
    setPassword("");
    setShowPassword(false);
    setE2eeEnabled(dto.e2ee_enabled);
    setE2eePassphrase("");
    setShowPassphrase(false);
    setAllowPlaintextSecrets(dto.allow_plaintext_secrets);
    setSessionOnly(dto.credentials_session_only);
    setAutoSyncOnStart(dto.auto_sync_on_start);
    setAutoSyncOnSave(dto.auto_sync_on_save);
  }, []);

  const syncConflictDefaults = useCallback((conflicts: SyncConflict[]) => {
    setConflictChoices((prev) => {
      const next: Record<string, ConflictResolutionChoice> = {};
      for (const item of conflicts) {
        next[item.key] = prev[item.key] ?? "keep_both";
      }
      return next;
    });
  }, []);

  const loadAll = useCallback(async () => {
    setLoading(true);
    try {
      const [cfg, st] = await Promise.all([
        backend.getWebDavConfig(),
        backend.getWebDavStatus(),
      ]);
      applyConfigDto(cfg);
      setStatus(st);
      onStatusChangedRef.current?.(st);
      if (st.pending_conflicts.length > 0) {
        syncConflictDefaults(st.pending_conflicts);
      }
    } catch (err) {
      setSaveFeedback({ kind: "error", text: normalizeError(err).message });
    } finally {
      setLoading(false);
    }
  }, [applyConfigDto, backend, syncConflictDefaults]);

  useEffect(() => {
    void loadAll();
  }, [loadAll, dataDir]);

  const buildDraftConfig = (): WebDavConfig => ({
    ...DEFAULT_CONFIG,
    enabled,
    remote_url: remoteUrl.trim(),
    remote_path: remotePath.trim() || "/kitepost",
    username: username.trim(),
    e2ee_enabled: e2eeEnabled,
    allow_plaintext_secrets: e2eeEnabled ? false : allowPlaintextSecrets,
    auto_sync_on_start: autoSyncOnStart,
    auto_sync_on_save: autoSyncOnSave,
  });

  const refreshStatus = async () => {
    try {
      const st = await backend.getWebDavStatus();
      setStatus(st);
      onStatusChangedRef.current?.(st);
      if (st.pending_conflicts.length > 0) {
        syncConflictDefaults(st.pending_conflicts);
      }
      return st;
    } catch {
      return null;
    }
  };

  const handleSaveConfig = async () => {
    if (saving) return;
    setSaveFeedback(null);
    setTestError(null);
    const config = buildDraftConfig();
    if (config.enabled && !config.remote_url) {
      setSaveFeedback({ kind: "error", text: "启用 WebDAV 同步前请先填写服务器地址。" });
      return;
    }
    if (
      config.enabled &&
      config.e2ee_enabled &&
      !e2eePassphrase &&
      !configDto?.has_e2ee_passphrase
    ) {
      setSaveFeedback({ kind: "error", text: "已开启端到端加密（E2EE），请填写同步口令。" });
      return;
    }

    setSaving(true);
    try {
      const saved = await backend.saveWebDavConfig({
        config,
        password: password ? password : null,
        e2ee_passphrase: e2eePassphrase ? e2eePassphrase : null,
        session_only: sessionOnly,
      });
      applyConfigDto(saved);
      await refreshStatus();
      setSaveFeedback({ kind: "info", text: "已保存 WebDAV 同步配置（凭据与工作区目录隔离）。" });
    } catch (err) {
      setSaveFeedback({ kind: "error", text: normalizeError(err).message });
    } finally {
      setSaving(false);
    }
  };

  const handleClearCredentials = async () => {
    if (saving) return;
    setSaving(true);
    setSaveFeedback(null);
    try {
      const updated = await backend.clearWebDavCredentials();
      applyConfigDto(updated);
      await refreshStatus();
      setSaveFeedback({ kind: "info", text: "已清除当前工作区保存的 WebDAV 密码与 E2EE 口令。" });
    } catch (err) {
      setSaveFeedback({ kind: "error", text: normalizeError(err).message });
    } finally {
      setSaving(false);
    }
  };

  const handleTestConnection = async () => {
    if (testing) return;
    setTesting(true);
    setTestResult(null);
    setTestError(null);
    try {
      const result = await backend.testWebDavConnection({
        config: buildDraftConfig(),
        password: password ? password : null,
        e2ee_passphrase: e2eePassphrase ? e2eePassphrase : null,
      });
      setTestResult(result);
    } catch (err) {
      setTestError(normalizeError(err));
    } finally {
      setTesting(false);
    }
  };

  const handleSync = async (mode: SyncMode) => {
    if (syncing) return;
    setSyncing(true);
    setSyncError(null);
    setSyncOutcome(null);
    try {
      const outcome = await backend.syncWebDav(mode);
      setSyncOutcome(outcome);
      if (outcome.status === "conflict" && outcome.conflicts.length > 0) {
        syncConflictDefaults(outcome.conflicts);
      }
      await refreshStatus();
      if (outcome.status === "synced") {
        await onWorkspaceChanged?.();
      }
    } catch (err) {
      setSyncError(normalizeError(err));
      await refreshStatus();
    } finally {
      setSyncing(false);
    }
  };

  const pendingConflicts: SyncConflict[] =
    syncOutcome?.status === "conflict" && syncOutcome.conflicts.length > 0
      ? syncOutcome.conflicts
      : status?.pending_conflicts ?? [];

  const setAllConflictChoices = (choice: ConflictResolutionChoice) => {
    const next: Record<string, ConflictResolutionChoice> = {};
    for (const item of pendingConflicts) {
      next[item.key] = choice;
    }
    setConflictChoices(next);
  };

  const handleResolveConflicts = async () => {
    if (resolving || pendingConflicts.length === 0) return;
    setResolving(true);
    setSyncError(null);
    try {
      const resolutions: ConflictResolution[] = pendingConflicts.map((conflict) => ({
        key: conflict.key,
        choice: conflictChoices[conflict.key] ?? "keep_both",
      }));
      const outcome = await backend.resolveWebDavConflicts(resolutions);
      setSyncOutcome(outcome);
      if (outcome.status === "conflict") {
        syncConflictDefaults(outcome.conflicts);
      }
      await refreshStatus();
      await onWorkspaceChanged?.();
    } catch (err) {
      setSyncError(normalizeError(err));
      await refreshStatus();
    } finally {
      setResolving(false);
    }
  };

  if (loading) {
    return <p className="muted">正在加载 WebDAV 同步配置…</p>;
  }

  const syncState = status?.enabled ? status.state : "unconfigured";

  return (
    <div className="webdav-sync-panel" data-testid="webdav-sync-panel">
      {/* Status Overview */}
      <section className="modal-section webdav-status-card">
        <div className="section-head">
          <div className="webdav-status-title">
            {syncState === "unconfigured" ? (
              <CloudOff size={15} strokeWidth={1.85} aria-hidden="true" />
            ) : (
              <Cloud size={15} strokeWidth={1.85} aria-hidden="true" />
            )}
            <strong>WebDAV 工作区同步</strong>
          </div>
          <div className="button-row">
            <span
              className={`badge ${
                syncState === "synced"
                  ? "ok"
                  : syncState === "conflict" || syncState === "error"
                    ? "bad"
                    : "neutral"
              }`}
              data-testid="webdav-status-badge"
            >
              {statusStateLabel(status)}
            </span>
            {status?.enabled && (
              <span className={`badge ${status.e2ee_enabled ? "ok" : "warn"}`}>
                {status.e2ee_enabled ? "E2EE 端到端加密" : "未加密（默认脱敏）"}
              </span>
            )}
          </div>
        </div>
        <p className="hint">
          默认关闭以维持 100% 本地离线。启用后仅同步 <code>collections/</code> 与{" "}
          <code>environments/</code>，绝不同步 <code>history/</code>、<code>cookies.json</code>、代理凭据或本机 UI 偏好。
        </p>
        {status?.last_error && (
          <div className="banner error" role="alert">
            上次同步异常：{status.last_error}
          </div>
        )}
      </section>

      {/* Visual Conflict Resolution Panel */}
      {pendingConflicts.length > 0 && (
        <section
          className="modal-section webdav-conflict-panel"
          data-testid="webdav-conflict-panel"
          aria-label="WebDAV 同步冲突解决"
        >
          <div className="section-head">
            <div className="webdav-conflict-title">
              <AlertTriangle size={15} strokeWidth={1.9} aria-hidden="true" />
              <h3>检测到 {pendingConflicts.length} 项并发冲突（已中止静默覆盖）</h3>
            </div>
            <div className="button-row">
              <button
                type="button"
                className="secondary-button small"
                disabled={resolving}
                onClick={() => setAllConflictChoices("keep_local")}
              >
                全部保留本地
              </button>
              <button
                type="button"
                className="secondary-button small"
                disabled={resolving}
                onClick={() => setAllConflictChoices("use_remote")}
              >
                全部采用远端
              </button>
              <button
                type="button"
                className="secondary-button small"
                disabled={resolving}
                onClick={() => setAllConflictChoices("keep_both")}
              >
                全部保留双份
              </button>
            </div>
          </div>

          <ul className="webdav-conflict-list">
            {pendingConflicts.map((conflict) => {
              const choice = conflictChoices[conflict.key] ?? "keep_both";
              return (
                <li
                  key={conflict.key}
                  className="webdav-conflict-item"
                  data-testid="webdav-conflict-item"
                >
                  <div className="webdav-conflict-item-head">
                    <div className="button-row">
                      <span className="badge neutral">
                        {conflict.entity_kind === "collection" ? "集合" : "环境"}
                      </span>
                      <strong>{conflict.name}</strong>
                    </div>
                    <span className="badge warn">{conflictKindLabel(conflict.conflict_kind)}</span>
                  </div>

                  <div className="webdav-conflict-compare">
                    <div className="webdav-conflict-side">
                      <span className="webdav-side-label">
                        本地版本
                        {conflict.local_updated_at_ms
                          ? ` · ${formatTimestamp(conflict.local_updated_at_ms)}`
                          : ""}
                      </span>
                      <p>{conflict.local_summary}</p>
                    </div>
                    <div className="webdav-conflict-side">
                      <span className="webdav-side-label">
                        远端版本
                        {conflict.remote_updated_at_ms
                          ? ` · ${formatTimestamp(conflict.remote_updated_at_ms)}`
                          : ""}
                      </span>
                      <p>{conflict.remote_summary}</p>
                    </div>
                  </div>

                  <div
                    className="segmented-control"
                    role="radiogroup"
                    aria-label={`冲突对象 ${conflict.name} 处理策略`}
                  >
                    {(
                      [
                        ["keep_local", "保留本地（覆盖远端）"],
                        ["use_remote", "采用远端（覆盖本地）"],
                        ["keep_both", "保留双份（远端另存副本）"],
                      ] as [ConflictResolutionChoice, string][]
                    ).map(([optValue, optLabel]) => (
                      <button
                        key={optValue}
                        type="button"
                        role="radio"
                        aria-checked={choice === optValue}
                        className={`segmented-option${choice === optValue ? " active" : ""}`}
                        disabled={resolving}
                        onClick={() =>
                          setConflictChoices((prev) => ({ ...prev, [conflict.key]: optValue }))
                        }
                      >
                        {optLabel}
                      </button>
                    ))}
                  </div>
                </li>
              );
            })}
          </ul>

          <div className="button-row">
            <button
              type="button"
              className="primary-button small"
              disabled={resolving}
              onClick={() => void handleResolveConflicts()}
            >
              {resolving ? "正在应用裁决…" : "应用冲突裁决并完成同步"}
            </button>
          </div>
        </section>
      )}

      {/* Server & Credentials Configuration */}
      <section className="modal-section">
        <h3>服务器与认证配置</h3>
        <label className="checkbox-field">
          <input
            type="checkbox"
            aria-label="启用当前工作区 WebDAV 同步"
            checked={enabled}
            onChange={(event) => setEnabled(event.target.checked)}
          />
          启用当前工作区 WebDAV 同步（兼容 Nextcloud、坚果云、Alist、群晖 NAS 与自建服务）
        </label>

        <div className="settings-grid">
          <label className="field">
            <span>WebDAV 服务器地址</span>
            <input
              type="url"
              aria-label="WebDAV 服务器地址"
              placeholder="例如 https://dav.example.com/dav"
              value={remoteUrl}
              onChange={(event) => setRemoteUrl(event.target.value)}
            />
          </label>
          <label className="field">
            <span>远端目录路径前缀</span>
            <input
              type="text"
              aria-label="远端目录路径"
              placeholder="/kitepost"
              value={remotePath}
              onChange={(event) => setRemotePath(event.target.value)}
            />
          </label>
          <label className="field">
            <span>用户名</span>
            <input
              type="text"
              aria-label="WebDAV 用户名"
              placeholder="WebDAV 账号"
              value={username}
              onChange={(event) => setUsername(event.target.value)}
            />
          </label>
          <label className="field">
            <span>密码 / 应用专用密码</span>
            <div className="password-field-row">
              <input
                type={showPassword ? "text" : "password"}
                aria-label="WebDAV 密码"
                placeholder={configDto?.has_password ? "已保存（留空保持不变）" : "输入 WebDAV 密码"}
                value={password}
                onChange={(event) => setPassword(event.target.value)}
              />
              <button
                type="button"
                className="secondary-button small"
                aria-label={showPassword ? "隐藏 WebDAV 密码" : "显示 WebDAV 密码"}
                onClick={() => setShowPassword((v) => !v)}
              >
                {showPassword ? (
                  <EyeOff size={13} strokeWidth={1.85} aria-hidden="true" />
                ) : (
                  <Eye size={13} strokeWidth={1.85} aria-hidden="true" />
                )}
              </button>
            </div>
          </label>
        </div>
      </section>

      {/* Privacy & E2EE Section */}
      <section className="modal-section">
        <h3>
          <Lock size={13} strokeWidth={1.9} aria-hidden="true" /> 隐私与端到端加密（E2EE）
        </h3>

        <label className="checkbox-field">
          <input
            type="checkbox"
            aria-label="启用端到端加密（E2EE）"
            checked={e2eeEnabled}
            onChange={(event) => setE2eeEnabled(event.target.checked)}
          />
          启用端到端加密（Argon2id + AES-256-GCM，推荐）
        </label>

        {e2eeEnabled ? (
          <div className="settings-subpanel">
            <label className="field">
              <span>E2EE 同步口令</span>
              <div className="password-field-row">
                <input
                  type={showPassphrase ? "text" : "password"}
                  aria-label="E2EE 同步口令"
                  placeholder={
                    configDto?.has_e2ee_passphrase
                      ? "已保存口令（留空保持不变）"
                      : "设置本地加密口令（多设备需保持一致）"
                  }
                  value={e2eePassphrase}
                  onChange={(event) => setE2eePassphrase(event.target.value)}
                />
                <button
                  type="button"
                  className="secondary-button small"
                  aria-label={showPassphrase ? "隐藏 E2EE 口令" : "显示 E2EE 口令"}
                  onClick={() => setShowPassphrase((v) => !v)}
                >
                  {showPassphrase ? (
                    <EyeOff size={13} strokeWidth={1.85} aria-hidden="true" />
                  ) : (
                    <Eye size={13} strokeWidth={1.85} aria-hidden="true" />
                  )}
                </button>
              </div>
            </label>
            <p className="hint">
              <ShieldCheck size={12} strokeWidth={1.9} aria-hidden="true" />{" "}
              集合、环境与清单在离开本机前完成加密，服务端仅保存密文；口令错误时立即报错且绝不修改本地工作区。
            </p>
          </div>
        ) : (
          <div className="settings-subpanel">
            <p className="hint">
              未开启 E2EE 时，默认对标记为 <code>secret</code> 的变量、请求头与鉴权凭据执行脱敏占位后上传。
            </p>
            <label className="checkbox-field">
              <input
                type="checkbox"
                aria-label="允许非加密模式上传敏感明文"
                checked={allowPlaintextSecrets}
                onChange={(event) => setAllowPlaintextSecrets(event.target.checked)}
              />
              允许在非加密模式下上传敏感明文（高风险，默认关闭）
            </label>
            {allowPlaintextSecrets && (
              <div className="banner warning" role="status" data-testid="webdav-plaintext-warning">
                <strong>风险提示：非加密明文上传已开启</strong>
                <p>建议仅在完全可信的局域网私有 WebDAV 服务中使用，或开启上方 E2EE 端到端加密。</p>
              </div>
            )}
          </div>
        )}

        <label className="checkbox-field">
          <input
            type="checkbox"
            aria-label="仅本次会话记住凭据"
            checked={sessionOnly}
            onChange={(event) => setSessionOnly(event.target.checked)}
          />
          仅本次会话记住 WebDAV 密码与 E2EE 口令（不写入本机凭据文件）
        </label>

        <div className="button-row">
          <label className="checkbox-field">
            <input
              type="checkbox"
              aria-label="启动或切换工作区时自动检查同步"
              checked={autoSyncOnStart}
              onChange={(event) => setAutoSyncOnStart(event.target.checked)}
            />
            启动时自动检查同步
          </label>
          <label className="checkbox-field">
            <input
              type="checkbox"
              aria-label="保存后自动防抖同步"
              checked={autoSyncOnSave}
              onChange={(event) => setAutoSyncOnSave(event.target.checked)}
            />
            保存后自动防抖同步
          </label>
        </div>
      </section>

      {saveFeedback && (
        <div
          className={`banner ${saveFeedback.kind === "error" ? "error" : "success"}`}
          role={saveFeedback.kind === "error" ? "alert" : "status"}
          data-testid="webdav-save-feedback"
        >
          {saveFeedback.text}
        </div>
      )}

      {testResult && (
        <div
          className={`banner ${testResult.ok ? "success" : "error"}`}
          role="status"
          data-testid="webdav-test-result"
        >
          <strong>
            <CheckCircle2 size={14} strokeWidth={2} aria-hidden="true" /> {testResult.message}
          </strong>
          <p className="hint">
            目标：{testResult.remote_url} · 远端清单：
            {testResult.has_manifest
              ? testResult.remote_encrypted
                ? "已存在（E2EE 加密）"
                : "已存在（未加密）"
              : "尚未初始化（首次同步自动创建）"}
          </p>
        </div>
      )}

      {testError && (
        <div className="banner error" role="alert" data-testid="webdav-test-error">
          <strong>{errorKindLabel(testError)}</strong>
          <p>{testError.message}</p>
        </div>
      )}

      {/* Save / Test / Clear actions */}
      <div className="button-row">
        <button
          type="button"
          className="primary-button small"
          disabled={saving}
          onClick={() => void handleSaveConfig()}
        >
          {saving ? "正在保存…" : "保存同步配置"}
        </button>
        <button
          type="button"
          className="secondary-button small"
          disabled={testing || !remoteUrl.trim()}
          onClick={() => void handleTestConnection()}
        >
          <PlugZap size={13} strokeWidth={1.85} aria-hidden="true" />
          {testing ? "测试中…" : "测试连接"}
        </button>
        {(configDto?.has_password || configDto?.has_e2ee_passphrase) && (
          <button
            type="button"
            className="secondary-button small danger-outline"
            disabled={saving}
            onClick={() => void handleClearCredentials()}
          >
            <Trash2 size={13} strokeWidth={1.85} aria-hidden="true" />
            清除已保存凭据
          </button>
        )}
      </div>

      {/* Manual Sync Execution */}
      <section className="modal-section webdav-actions-section">
        <h3>手动同步操作</h3>
        <div className="button-row">
          <button
            type="button"
            className="primary-button small"
            disabled={syncing || !configDto?.enabled}
            onClick={() => void handleSync("bidirectional")}
          >
            <RefreshCw size={13} strokeWidth={1.85} className={syncing ? "spin" : ""} aria-hidden="true" />
            {syncing ? "同步中…" : "立即同步（双向增量）"}
          </button>
          <button
            type="button"
            className="secondary-button small"
            disabled={syncing || !configDto?.enabled}
            onClick={() => void handleSync("pull_only")}
          >
            <ArrowDownToLine size={13} strokeWidth={1.85} aria-hidden="true" />
            仅从远端拉取
          </button>
          <button
            type="button"
            className="secondary-button small"
            disabled={syncing || !configDto?.enabled}
            onClick={() => void handleSync("push_only")}
          >
            <ArrowUpFromLine size={13} strokeWidth={1.85} aria-hidden="true" />
            仅推送到远端
          </button>
        </div>

        {syncOutcome && syncOutcome.status === "synced" && (
          <div className="banner success" role="status" data-testid="webdav-sync-outcome">
            <strong>同步完成</strong>
            <p>
              上传：{syncOutcome.uploaded_collections} 集合 / {syncOutcome.uploaded_environments} 环境 ·
              拉取：{syncOutcome.downloaded_collections} 集合 / {syncOutcome.downloaded_environments} 环境 ·
              删除：本地 {syncOutcome.deleted_local} / 远端 {syncOutcome.deleted_remote}
            </p>
          </div>
        )}

        {syncError && (
          <div className="banner error" role="alert" data-testid="webdav-sync-error">
            <strong>{errorKindLabel(syncError)}</strong>
            <p>{syncError.message}</p>
          </div>
        )}
      </section>
    </div>
  );
}
