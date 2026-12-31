import { useState } from "react";

import { maskValue } from "../lib";
import type { Param, Variable } from "../types";

interface ParamListEditorProps {
  params: Param[];
  onChange: (params: Param[]) => void;
  kindLabel: string;
  addLabel?: string;
  emptyText?: string;
}

export function ParamListEditor({
  params,
  onChange,
  kindLabel,
  addLabel,
  emptyText,
}: ParamListEditorProps) {
  const [revealed, setRevealed] = useState<Set<number>>(new Set());

  const update = (index: number, patch: Partial<Param>) => {
    if (patch.secret !== undefined) {
      // Re-marking a row as secret always returns it to the masked state.
      setRevealed((current) => {
        if (!current.has(index)) {
          return current;
        }
        const next = new Set(current);
        next.delete(index);
        return next;
      });
    }
    onChange(params.map((param, i) => (i === index ? { ...param, ...patch } : param)));
  };

  const toggleRevealed = (index: number) => {
    setRevealed((current) => {
      const next = new Set(current);
      if (next.has(index)) {
        next.delete(index);
      } else {
        next.add(index);
      }
      return next;
    });
  };

  const removeAt = (index: number) => {
    // Reveal state follows the row identity instead of leaking to the row that
    // shifts into the removed index.
    setRevealed((current) => {
      const next = new Set<number>();
      for (const idx of current) {
        if (idx < index) {
          next.add(idx);
        } else if (idx > index) {
          next.add(idx - 1);
        }
      }
      return next;
    });
    onChange(params.filter((_, i) => i !== index));
  };

  return (
    <div className="kv-editor">
      {params.length === 0 && <p className="muted">{emptyText ?? `暂无${kindLabel}`}</p>}
      {params.length > 0 && (
        <table className="kv-table">
          <thead>
            <tr>
              <th>启用</th>
              <th>名称</th>
              <th>值</th>
              <th>敏感</th>
              <th>操作</th>
            </tr>
          </thead>
          <tbody>
            {params.map((param, index) => {
              const masked = param.secret && !revealed.has(index);
              return (
                <tr key={index}>
                  <td>
                    <input
                      type="checkbox"
                      aria-label={`启用${kindLabel} ${index + 1}`}
                      checked={param.enabled}
                      onChange={(event) => update(index, { enabled: event.target.checked })}
                    />
                  </td>
                  <td>
                    <input
                      aria-label={`${kindLabel}名 ${index + 1}`}
                      value={param.key}
                      placeholder="名称"
                      onChange={(event) => update(index, { key: event.target.value })}
                    />
                  </td>
                  <td className="kv-value-cell">
                    <input
                      aria-label={`${kindLabel}值 ${index + 1}`}
                      value={masked ? maskValue(param.value) : param.value}
                      readOnly={masked}
                      placeholder="值"
                      onChange={(event) => update(index, { value: event.target.value })}
                    />
                    {param.secret && (
                      <button
                        type="button"
                        className="link-button"
                        aria-label={`${masked ? "显示" : "隐藏"}${kindLabel}值 ${index + 1}`}
                        onClick={() => toggleRevealed(index)}
                      >
                        {masked ? "显示" : "隐藏"}
                      </button>
                    )}
                  </td>
                  <td>
                    <input
                      type="checkbox"
                      aria-label={`敏感${kindLabel} ${index + 1}`}
                      checked={param.secret}
                      onChange={(event) => update(index, { secret: event.target.checked })}
                    />
                  </td>
                  <td>
                    <button
                      type="button"
                      className="link-button danger"
                      aria-label={`删除${kindLabel} ${index + 1}`}
                      onClick={() => removeAt(index)}
                    >
                      删除
                    </button>
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      )}
      <button
        type="button"
        className="secondary-button"
        onClick={() =>
          onChange([...params, { key: "", value: "", enabled: true, secret: false }])
        }
      >
        {addLabel ?? `添加${kindLabel}`}
      </button>
    </div>
  );
}

interface VariablesEditorProps {
  variables: Variable[];
  onChange: (variables: Variable[]) => void;
}

export function VariablesEditor({ variables, onChange }: VariablesEditorProps) {
  const [revealed, setRevealed] = useState<Set<number>>(new Set());

  const update = (index: number, patch: Partial<Variable>) => {
    if (patch.secret !== undefined) {
      // Re-marking a row as secret always returns it to the masked state.
      setRevealed((current) => {
        if (!current.has(index)) {
          return current;
        }
        const next = new Set(current);
        next.delete(index);
        return next;
      });
    }
    onChange(
      variables.map((variable, i) => (i === index ? { ...variable, ...patch } : variable)),
    );
  };

  const toggleRevealed = (index: number) => {
    setRevealed((current) => {
      const next = new Set(current);
      if (next.has(index)) {
        next.delete(index);
      } else {
        next.add(index);
      }
      return next;
    });
  };

  const removeAt = (index: number) => {
    // Reveal state follows the row identity instead of leaking to the row that
    // shifts into the removed index.
    setRevealed((current) => {
      const next = new Set<number>();
      for (const idx of current) {
        if (idx < index) {
          next.add(idx);
        } else if (idx > index) {
          next.add(idx - 1);
        }
      }
      return next;
    });
    onChange(variables.filter((_, i) => i !== index));
  };

  return (
    <div className="kv-editor">
      {variables.length === 0 && <p className="muted">暂无变量</p>}
      {variables.length > 0 && (
        <table className="kv-table">
          <thead>
            <tr>
              <th>启用</th>
              <th>变量名</th>
              <th>变量值</th>
              <th>敏感</th>
              <th>操作</th>
            </tr>
          </thead>
          <tbody>
            {variables.map((variable, index) => {
              const masked = variable.secret && !revealed.has(index);
              return (
                <tr key={index}>
                  <td>
                    <input
                      type="checkbox"
                      aria-label={`启用变量 ${index + 1}`}
                      checked={variable.enabled}
                      onChange={(event) => update(index, { enabled: event.target.checked })}
                    />
                  </td>
                  <td>
                    <input
                      aria-label={`变量名 ${index + 1}`}
                      value={variable.key}
                      placeholder="变量名"
                      onChange={(event) => update(index, { key: event.target.value })}
                    />
                  </td>
                  <td className="kv-value-cell">
                    <input
                      aria-label={`变量值 ${index + 1}`}
                      value={masked ? maskValue(variable.value) : variable.value}
                      readOnly={masked}
                      placeholder="变量值"
                      onChange={(event) => update(index, { value: event.target.value })}
                    />
                    {variable.secret && (
                      <button
                        type="button"
                        className="link-button"
                        aria-label={`${masked ? "显示" : "隐藏"}变量值 ${index + 1}`}
                        onClick={() => toggleRevealed(index)}
                      >
                        {masked ? "显示" : "隐藏"}
                      </button>
                    )}
                  </td>
                  <td>
                    <input
                      type="checkbox"
                      aria-label={`敏感变量 ${index + 1}`}
                      checked={variable.secret}
                      onChange={(event) => update(index, { secret: event.target.checked })}
                    />
                  </td>
                  <td>
                    <button
                      type="button"
                      className="link-button danger"
                      aria-label={`删除变量 ${index + 1}`}
                      onClick={() => removeAt(index)}
                    >
                      删除
                    </button>
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      )}
      <button
        type="button"
        className="secondary-button"
        onClick={() =>
          onChange([...variables, { key: "", value: "", enabled: true, secret: false }])
        }
      >
        添加变量
      </button>
    </div>
  );
}
