import { useEffect, useMemo, useRef, useState } from "react";

import { formatShortcut } from "../hooks/useShortcuts";
import { workspaceDisplayName } from "../lib";
import type { Environment } from "../types";
import {
  getSafePreviewValue,
  sourceKindShortLabel,
  type ResolvedVariable,
} from "../variables";
import { Braces, BrandLogo, Folder, Lock, Plus, Search, X } from "./ui/Icons";
import { SelectMenu, type SelectOption } from "./ui/SelectMenu";

interface TopBarProps {
  dataDir: string;
  environments: Environment[];
  activeEnvironmentId: string | null;
  activeEnvironment: Environment | null;
  quickViewVariables: ResolvedVariable[];
  disabled?: boolean;
  onGoHome: () => void;
  onOpenWorkspaceSettings: () => void;
  onOpenCommandPalette: () => void;
  onChangeEnvironment: (environmentId: string | null) => void;
  onOpenEnvironmentTab: (environment: Environment) => void;
  onNewRequest: () => void;
}

export function TopBar({
  dataDir,
  environments,
  activeEnvironmentId,
  activeEnvironment,
  quickViewVariables,
  disabled = false,
  onGoHome,
  onOpenWorkspaceSettings,
  onOpenCommandPalette,
  onChangeEnvironment,
  onOpenEnvironmentTab,
  onNewRequest,
}: TopBarProps) {
  const [showQuickVars, setShowQuickVars] = useState(false);
  const quickVarsRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!showQuickVars) return;
    const handlePointerDown = (event: MouseEvent) => {
      if (quickVarsRef.current && !quickVarsRef.current.contains(event.target as Node)) {
        setShowQuickVars(false);
      }
    };
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        setShowQuickVars(false);
      }
    };
    window.addEventListener("mousedown", handlePointerDown);
    window.addEventListener("keydown", handleKeyDown);
    return () => {
      window.removeEventListener("mousedown", handlePointerDown);
      window.removeEventListener("keydown", handleKeyDown);
    };
  }, [showQuickVars]);

  const envOptions = useMemo<SelectOption[]>(() => {
    const base: SelectOption[] = [
      { value: "", label: "无环境", dotColor: "var(--text-muted)" },
    ];
    for (const env of environments) {
      base.push({
        value: env.id,
        label: env.name,
        dotColor: env.id === activeEnvironmentId ? "var(--success)" : "var(--accent)",
      });
    }
    return base;
  }, [activeEnvironmentId, environments]);

  return (
    <header className="top-bar" data-testid="app-topbar">
      <div className="top-bar-left">
        <button
          type="button"
          className="brand-home-button"
          aria-label="返回工作区首页"
          title="Kitepost · 返回欢迎页"
          onClick={onGoHome}
        >
          <BrandLogo size={19} />
          <span className="brand-name">Kitepost</span>
        </button>

        <span className="top-bar-sep" aria-hidden="true">/</span>

        <button
          type="button"
          title={dataDir || "切换本地工作区"}
          aria-label="切换本地工作区"
          className="workspace-pill"
          onClick={onOpenWorkspaceSettings}
        >
          <Folder size={13} strokeWidth={1.8} aria-hidden="true" />
          <span className="workspace-pill-text">
            {dataDir ? workspaceDisplayName(dataDir) : "本地工作区"}
          </span>
        </button>
      </div>

      <div className="top-bar-center">
        <button
          type="button"
          className="command-trigger"
          aria-label="打开命令面板"
          title={`命令面板 (${formatShortcut("Mod+K")})`}
          disabled={disabled}
          onClick={onOpenCommandPalette}
        >
          <Search size={13} strokeWidth={1.85} className="command-trigger-icon" aria-hidden="true" />
          <span className="command-trigger-label">搜索请求、环境或命令…</span>
          <kbd className="shortcut-kbd">{formatShortcut("Mod+K")}</kbd>
        </button>
      </div>

      <div className="top-bar-right">
        <div className="header-env-group" ref={quickVarsRef}>
          <SelectMenu
            ariaLabel="环境切换器"
            value={activeEnvironmentId ?? ""}
            options={envOptions}
            size="sm"
            align="right"
            className="env-select-capsule"
            triggerClassName="env-select-trigger"
            disabled={disabled}
            onChange={(next) => onChangeEnvironment(next || null)}
          />

          <button
            type="button"
            className={`icon-pill-button${showQuickVars ? " active" : ""}`}
            aria-label="快速查看当前环境变量"
            aria-expanded={showQuickVars}
            title="快速查看当前作用域变量（只读且敏感脱敏）"
            disabled={disabled}
            onClick={() => setShowQuickVars((open) => !open)}
          >
            <Braces size={14} strokeWidth={1.8} aria-hidden="true" />
          </button>

          {showQuickVars && (
            <div
              className="quick-vars-popover"
              role="region"
              aria-label="当前环境变量快查"
              data-testid="quick-vars-popover"
            >
              <div className="quick-vars-header">
                <strong>
                  {activeEnvironment ? `环境：${activeEnvironment.name}` : "未选择活动环境"}
                </strong>
                <div className="button-row">
                  {activeEnvironment && (
                    <button
                      type="button"
                      className="link-button"
                      onClick={() => {
                        setShowQuickVars(false);
                        onOpenEnvironmentTab(activeEnvironment);
                      }}
                    >
                      在主区编辑
                    </button>
                  )}
                  <button
                    type="button"
                    className="icon-ghost-button"
                    aria-label="关闭变量快查"
                    onClick={() => setShowQuickVars(false)}
                  >
                    <X size={13} strokeWidth={1.9} aria-hidden="true" />
                  </button>
                </div>
              </div>
              {quickViewVariables.length === 0 ? (
                <p className="muted">当前作用域暂无已启用变量。</p>
              ) : (
                <table className="quick-vars-table">
                  <thead>
                    <tr>
                      <th>变量名</th>
                      <th>值（只读）</th>
                      <th>来源</th>
                    </tr>
                  </thead>
                  <tbody>
                    {quickViewVariables.map((entry) => {
                      const preview = getSafePreviewValue(entry);
                      return (
                        <tr key={`${entry.sourceKind}:${entry.key}`}>
                          <td>
                            <code>{entry.key}</code>
                          </td>
                          <td className="quick-vars-value">
                            {preview.redacted && (
                              <span className="var-secret-pill">
                                <Lock size={10} strokeWidth={2} aria-hidden="true" />
                                敏感
                              </span>
                            )}
                            <code>{preview.text}</code>
                          </td>
                          <td>
                            <span className={`var-source-pill ${entry.sourceKind}`}>
                              {sourceKindShortLabel(entry.sourceKind)}
                            </span>
                          </td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              )}
            </div>
          )}
        </div>

        <button
          type="button"
          className="topbar-new-btn"
          aria-label="新建空白请求"
          title={`新建临时请求 (${formatShortcut("Mod+N")})`}
          disabled={disabled}
          onClick={onNewRequest}
        >
          <Plus size={14} strokeWidth={2} aria-hidden="true" />
        </button>
      </div>
    </header>
  );
}
