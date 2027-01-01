import { useState } from "react";

import type { Environment } from "../types";
import { VariablesEditor } from "./KeyValueEditor";

export interface EnvironmentWorkspaceProps {
  environment: Environment;
  dirty: boolean;
  isActive: boolean;
  saving?: boolean;
  onChange: (draft: Environment) => void;
  onSave: () => void | Promise<void>;
  onDelete: () => void | Promise<void>;
  onDuplicate: () => void | Promise<void>;
  onSetActive: () => void | Promise<void>;
}

export function EnvironmentWorkspace({
  environment,
  dirty,
  isActive,
  saving = false,
  onChange,
  onSave,
  onDelete,
  onDuplicate,
  onSetActive,
}: EnvironmentWorkspaceProps) {
  const [filterQuery, setFilterQuery] = useState("");

  const totalCount = environment.variables.length;
  const enabledCount = environment.variables.filter((v) => v.enabled && v.key.trim() !== "").length;
  const secretCount = environment.variables.filter((v) => v.secret).length;

  return (
    <section className="container-editor env-workspace" aria-label="环境设置">
      <div className="editor-header">
        <div className="env-workspace-title">
          <h2>环境管理</h2>
          {isActive && <span className="badge ok">当前活动环境</span>}
          {dirty && <span className="dirty-pill">未保存修改</span>}
        </div>
        <div className="button-row">
          {!isActive && (
            <button
              type="button"
              className="secondary-button"
              disabled={saving}
              onClick={() => void onSetActive()}
            >
              设为当前环境
            </button>
          )}
          <button
            type="button"
            className="secondary-button"
            disabled={saving}
            onClick={() => void onDuplicate()}
          >
            复制环境
          </button>
          <button
            type="button"
            className="primary-button"
            disabled={saving}
            title="Ctrl / ⌘ + S"
            onClick={() => void onSave()}
          >
            保存环境
          </button>
          <button
            type="button"
            className="secondary-button danger-outline"
            disabled={saving}
            onClick={() => void onDelete()}
          >
            删除环境
          </button>
        </div>
      </div>

      <div className="env-workspace-meta">
        <label className="field env-name-field">
          <span>环境名称</span>
          <input
            aria-label="环境名称"
            value={environment.name}
            placeholder="例如：开发环境 / 生产环境"
            onChange={(event) => onChange({ ...environment, name: event.target.value })}
          />
        </label>

        <label className="field env-search-field">
          <span>筛选变量</span>
          <input
            type="search"
            aria-label="搜索环境变量"
            value={filterQuery}
            placeholder="按变量名或非敏感值筛选…"
            onChange={(event) => setFilterQuery(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Escape") setFilterQuery("");
            }}
          />
        </label>
      </div>

      <section className="editor-section">
        <div className="env-vars-head">
          <h3>环境变量</h3>
          <span className="hint" data-testid="env-vars-summary">
            共 {totalCount} 项 · 已启用 {enabledCount} 项
            {secretCount > 0 ? ` · 敏感 ${secretCount} 项` : ""}
          </span>
        </div>
        <VariablesEditor
          variables={environment.variables}
          filterQuery={filterQuery}
          allowBulkEdit
          onChange={(variables) => onChange({ ...environment, variables })}
        />
        {secretCount > 0 && (
          <p className="hint">
            敏感变量默认遮罩显示，点击“显示”可临时查看明文；切换标签或关闭环境视图后会自动恢复遮罩。
          </p>
        )}
      </section>
    </section>
  );
}
