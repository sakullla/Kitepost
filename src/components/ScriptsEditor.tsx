import { addScriptEvent, removeScriptEvent, updateScriptEventCode } from "../lib";
import type { ScriptStage, Scripts } from "../types";

interface ScriptsEditorProps {
  scripts: Scripts;
  onChange: (scripts: Scripts) => void;
}

const STAGES: {
  stage: ScriptStage;
  label: string;
  addLabel: string;
  placeholder: string;
}[] = [
  {
    stage: "pre_request",
    label: "前置脚本",
    addLabel: "添加前置脚本",
    placeholder: "// 请求发送前执行，例如：pm.variables.set('client', 'kitepost-ui')",
  },
  {
    stage: "post_response",
    label: "响应脚本",
    addLabel: "添加响应脚本",
    placeholder: "// 收到响应后执行，例如：pm.test('状态码为 200', () => pm.response.to.have.status(200))",
  },
];

export function ScriptsEditor({ scripts, onChange }: ScriptsEditorProps) {
  return (
    <div className="scripts-editor">
      {STAGES.map(({ stage, label, addLabel, placeholder }) => {
        const entries = scripts.events
          .map((event, index) => ({ event, index }))
          .filter(({ event }) => event.stage === stage);
        return (
          <section className="script-stage" key={stage} aria-label={label}>
            <div className="script-stage-head">
              <h3>{label}</h3>
              <button
                type="button"
                className="secondary-button small"
                onClick={() => onChange(addScriptEvent(scripts, stage))}
              >
                {addLabel}
              </button>
            </div>
            {entries.length === 0 && <p className="muted">暂无{label}</p>}
            {entries.map(({ event, index }, position) => (
              <div className="script-event" key={index}>
                <div className="script-event-head">
                  <span>
                    {label} {position + 1}
                  </span>
                  <button
                    type="button"
                    className="link-button danger"
                    aria-label={`删除${label} ${position + 1}`}
                    onClick={() => onChange(removeScriptEvent(scripts, index))}
                  >
                    删除
                  </button>
                </div>
                <textarea
                  className="code-textarea"
                  aria-label={`${label} ${position + 1}`}
                  rows={6}
                  spellCheck={false}
                  value={event.code}
                  placeholder={placeholder}
                  onChange={(changeEvent) =>
                    onChange(updateScriptEventCode(scripts, index, changeEvent.target.value))
                  }
                />
              </div>
            ))}
          </section>
        );
      })}
      <p className="hint">
        每个脚本事件按原顺序在独立上下文中执行，顺序为 集合 → 外层文件夹 → 内层文件夹 → 请求。
      </p>
    </div>
  );
}
