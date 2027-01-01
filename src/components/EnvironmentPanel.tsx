import { useEffect, useState } from "react";

import type { Environment } from "../types";
import { VariablesEditor } from "./KeyValueEditor";

interface EnvironmentPanelProps {
  visible: boolean;
  environments: Environment[];
  activeEnvironmentId: string | null;
  onCreate: (name: string) => Promise<boolean>;
  onSave: (environment: Environment) => Promise<boolean>;
  onDelete: (id: string) => Promise<void>;
}

export function EnvironmentPanel({
  visible,
  environments,
  activeEnvironmentId,
  onCreate,
  onSave,
  onDelete,
}: EnvironmentPanelProps) {
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [drafts, setDrafts] = useState<Record<string, Environment>>({});
  const [newName, setNewName] = useState("");
  const [busy, setBusy] = useState(false);
  const selected = environments.find((item) => item.id === selectedId) ?? environments[0];
  const draft = selected && (drafts[selected.id] ?? selected);
  const setDraft = (value: Environment) => {
    setDrafts((current) => ({ ...current, [value.id]: value }));
  };

  useEffect(() => {
    if (selected?.id) setSelectedId(selected.id);
    setDrafts((current) => {
      const removed = Object.keys(current).filter((id) => !environments.some((env) => env.id === id));
      if (!removed.length) return current;
      const next = { ...current };
      for (const id of removed) delete next[id];
      return next;
    });
  }, [environments, selected?.id]);

  // Unmount the variable editor on tab changes so revealed secrets are masked
  // again, while preserving unsaved values in memory for each environment.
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

  const save = async () => {
    if (!draft || busy) {
      return;
    }
    setBusy(true);
    try {
      if (await onSave(draft)) {
        setDrafts((current) => {
          if (current[draft.id] !== draft) return current;
          const next = { ...current };
          delete next[draft.id];
          return next;
        });
      }
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="sidebar-content" role="tabpanel" aria-label="环境">
      <form
        className="inline-form"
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
          新建环境
        </button>
      </form>

      {environments.length === 0 && <p className="muted">暂无环境</p>}

      <ul className="env-list">
        {environments.map((environment) => (
          <li key={environment.id}>
            <button
              type="button"
              className={`env-item ${selected?.id === environment.id ? "active" : ""}`}
              aria-label={`选择环境 ${environment.name}`}
              onClick={() => setSelectedId(environment.id)}
            >
              <span>{environment.name}</span>
              {drafts[environment.id] && <span className="dirty-pill">未保存</span>}
              {environment.id === activeEnvironmentId && (
                <span className="badge ok">当前</span>
              )}
            </button>
          </li>
        ))}
      </ul>

      {draft && (
        <div
          className="env-editor"
          onKeyDown={(event) => {
            if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "s") {
              event.preventDefault();
              if (!event.repeat && !event.nativeEvent.isComposing) void save();
            }
          }}
        >
          <label className="field">
            <span>环境名称</span>
            <input
              aria-label="环境名称"
              value={draft.name}
              onChange={(event) => setDraft({ ...draft, name: event.target.value })}
            />
          </label>
          <h3>环境变量</h3>
          <VariablesEditor
            key={draft.id}
            variables={draft.variables}
            onChange={(variables) => setDraft({ ...draft, variables })}
          />
          <div className="button-row">
            <button type="button" className="primary-button small" disabled={busy} onClick={() => void save()}>
              保存环境
            </button>
            <button
              type="button"
              className="secondary-button small danger-outline"
              disabled={busy}
              onClick={() => void onDelete(draft.id)}
            >
              删除环境
            </button>
          </div>
          {draft.variables.some((variable) => variable.secret) && (
            <p className="hint">敏感变量默认遮罩显示，点击“显示”可临时查看明文。</p>
          )}
        </div>
      )}
    </div>
  );
}
