import { scriptsStageCode, setScriptsStageCode } from "../lib";
import type { ScriptStage, Scripts } from "../types";

interface ScriptsEditorProps {
  scripts: Scripts;
  onChange: (scripts: Scripts) => void;
}

const STAGES: { stage: ScriptStage; label: string; placeholder: string }[] = [
  {
    stage: "pre_request",
    label: "前置脚本",
    placeholder: "// 请求发送前执行，例如：pm.variables.set('client', 'kitepost-ui')",
  },
  {
    stage: "post_response",
    label: "响应脚本",
    placeholder: "// 收到响应后执行，例如：pm.test('状态码为 200', () => pm.response.to.have.status(200))",
  },
];

export function ScriptsEditor({ scripts, onChange }: ScriptsEditorProps) {
  return (
    <div className="scripts-editor">
      {STAGES.map(({ stage, label, placeholder }) => (
        <label className="field" key={stage}>
          <span>{label}</span>
          <textarea
            className="code-textarea"
            aria-label={label}
            rows={7}
            spellCheck={false}
            value={scriptsStageCode(scripts, stage)}
            placeholder={placeholder}
            onChange={(event) =>
              onChange(setScriptsStageCode(scripts, stage, event.target.value))
            }
          />
        </label>
      ))}
      <p className="hint">
        脚本按 集合 → 外层文件夹 → 内层文件夹 → 请求 的顺序执行。
      </p>
    </div>
  );
}
