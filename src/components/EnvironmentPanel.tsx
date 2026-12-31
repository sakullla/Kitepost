import { useEffect, useState } from "react";

import { clone } from "../lib";
import type { Environment } from "../types";
import { VariablesEditor } from "./KeyValueEditor";

interface EnvironmentPanelProps {
  environments: Environment[];
  activeEnvironmentId: string | null;
  onCreate: (name: string) => Promise<void>;
  onSave: (environment: Environment) => Promise<void>;
  onDelete: (id: string) => Promise<void>;
}

export function EnvironmentPanel({
  environments,
  activeEnvironmentId,
  onCreate,
  onSave,
  onDelete,
}: EnvironmentPanelProps) {
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [draft, setDraft] = useState<Environment | null>(null);
  const [newName, setNewName] = useState("");
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (environments.length === 0) {
      setSelectedId(null);
      setDraft(null);
      return;
    }
    const currentExists =
      selectedId !== null &&
      environments.some((environment) => environment.id === selectedId);
    const nextId = currentExists ? selectedId : environments[0].id;
    if (nextId !== selectedId) {
      setSelectedId(nextId);
    }
    setDraft((current) => {
      // Keep unsaved edits for the currently selected environment across
      // unrelated workspace reloads; only load a draft when switching to a
      // different environment (or when none exists yet).
      if (current && current.id === nextId) {
        return current;
      }
      const selected = environments.find((environment) => environment.id === nextId);
      return selected ? clone(selected) : null;
    });
  }, [environments, selectedId]);

  const selectEnvironment = (id: string) => {
    setSelectedId(id);
    const environment = environments.find((item) => item.id === id);
    setDraft(environment ? clone(environment) : null);
  };

  const create = async () => {
    if (!newName.trim() || busy) {
      return;
    }
    setBusy(true);
    try {
      await onCreate(newName.trim());
      setNewName("");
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
      await onSave(draft);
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
              className={`env-item ${selectedId === environment.id ? "active" : ""}`}
              aria-label={`选择环境 ${environment.name}`}
              onClick={() => selectEnvironment(environment.id)}
            >
              {environment.name}
              {environment.id === activeEnvironmentId && (
                <span className="badge ok">当前</span>
              )}
            </button>
          </li>
        ))}
      </ul>

      {draft && (
        <div className="env-editor">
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
