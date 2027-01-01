import { useState } from "react";

import type { Environment } from "../types";
import { Check, Copy, Globe, Plus, Trash2 } from "./ui/Icons";

interface EnvironmentPanelProps {
  visible: boolean;
  environments: Environment[];
  activeEnvironmentId: string | null;
  selectedEnvironmentId?: string | null;
  dirtyEnvironmentIds?: Set<string>;
  onCreate: (name: string) => Promise<boolean>;
  onSave?: (environment: Environment) => Promise<boolean>;
  onDelete: (id: string) => Promise<void>;
  onOpenEnvironment?: (environment: Environment) => void;
  onSetActiveEnvironment?: (id: string | null) => Promise<void> | void;
  onDuplicateEnvironment?: (environment: Environment) => Promise<void> | void;
}

export function EnvironmentPanel({
  visible,
  environments,
  activeEnvironmentId,
  selectedEnvironmentId = null,
  dirtyEnvironmentIds,
  onCreate,
  onDelete,
  onOpenEnvironment,
  onSetActiveEnvironment,
  onDuplicateEnvironment,
}: EnvironmentPanelProps) {
  const [newName, setNewName] = useState("");
  const [busy, setBusy] = useState(false);

  if (!visible) return null;

  const create = async () => {
    if (!newName.trim() || busy) {
      return;
    }
    setBusy(true);
    try {
      if (await onCreate(newName.trim())) setNewName("");
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="sidebar-content" role="tabpanel" aria-label="环境">
      <form
        className="inline-form env-create-form"
        onSubmit={(event) => {
          event.preventDefault();
          void create();
        }}
      >
        <input
          aria-label="新环境名称"
          value={newName}
          placeholder="新环境名称"
          onChange={(event) => setNewName(event.target.value)}
        />
        <button type="submit" className="primary-button small" disabled={busy || !newName.trim()}>
          <Plus size={13} strokeWidth={2} aria-hidden="true" />
          新建环境
        </button>
      </form>

      {environments.length === 0 && (
        <div className="sidebar-empty">
          <Globe size={22} strokeWidth={1.5} aria-hidden="true" />
          <p className="muted">暂无环境，创建后可在主工作区编辑变量。</p>
        </div>
      )}

      <ul className="env-list">
        {environments.map((environment) => {
          const isActive = environment.id === activeEnvironmentId;
          const isSelected = environment.id === selectedEnvironmentId;
          const isDirty = dirtyEnvironmentIds?.has(environment.id) ?? false;
          const enabledCount = environment.variables.filter(
            (v) => v.enabled && v.key.trim() !== "",
          ).length;

          return (
            <li key={environment.id} className="env-list-entry">
              <div className={`env-card${isSelected ? " active" : ""}${isActive ? " is-active-env" : ""}`}>
                <button
                  type="button"
                  className={`env-item${isSelected ? " active" : ""}`}
                  aria-label={`选择环境 ${environment.name}`}
                  onClick={() => onOpenEnvironment?.(environment)}
                >
                  <span className="env-item-title-row">
                    <span
                      className={`env-status-dot${isActive ? " active" : ""}`}
                      aria-hidden="true"
                    />
                    <span className="env-item-name" title={environment.name}>
                      {environment.name}
                    </span>
                  </span>
                  <span className="env-item-meta">
                    <span className="env-var-count">{enabledCount} 项</span>
                    {isDirty && <span className="dirty-pill">未保存</span>}
                    {isActive && <span className="badge ok">当前</span>}
                  </span>
                </button>
                <div className="env-card-actions">
                  {onSetActiveEnvironment && (
                    <button
                      type="button"
                      className="link-button inline-icon-link"
                      aria-label={
                        isActive
                          ? `取消激活环境 ${environment.name}`
                          : `设为当前环境 ${environment.name}`
                      }
                      onClick={() => void onSetActiveEnvironment(isActive ? null : environment.id)}
                    >
                      <Check size={12} strokeWidth={2} aria-hidden="true" />
                      {isActive ? "取消当前" : "设为当前"}
                    </button>
                  )}
                  {onDuplicateEnvironment && (
                    <button
                      type="button"
                      className="link-button inline-icon-link"
                      aria-label={`复制环境 ${environment.name}`}
                      onClick={() => void onDuplicateEnvironment(environment)}
                    >
                      <Copy size={12} strokeWidth={1.85} aria-hidden="true" />
                      复制
                    </button>
                  )}
                  <button
                    type="button"
                    className="link-button danger inline-icon-link"
                    aria-label={`删除环境 ${environment.name}`}
                    onClick={() => void onDelete(environment.id)}
                  >
                    <Trash2 size={12} strokeWidth={1.85} aria-hidden="true" />
                    删除
                  </button>
                </div>
              </div>
            </li>
          );
        })}
      </ul>

      {environments.length > 0 && (
        <p className="hint">点击环境名称可在右侧主工作区宽敞编辑、筛选与批量维护环境变量。</p>
      )}
    </div>
  );
}
