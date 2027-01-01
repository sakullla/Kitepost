import { useRef } from "react";
import { Plus, Search, Trash2 } from "lucide-react";

import { addScriptEvent, removeScriptEvent, updateScriptEventCode } from "../lib";
import type { ScriptStage, Scripts } from "../types";
import { CodeEditor, type CodeEditorHandle } from "./CodeEditor";

interface ScriptsEditorProps {
  scripts: Scripts;
  onChange: (scripts: Scripts) => void;
  fillHeight?: boolean;
}

interface ScriptSnippet {
  id: string;
  label: string;
  code: string;
}

const SCRIPT_SNIPPETS: Record<ScriptStage, readonly ScriptSnippet[]> = {
  pre_request: [
    {
      id: "env-get",
      label: "读取环境变量",
      code: 'const value = pm.environment.get("key");',
    },
    {
      id: "env-set",
      label: "设置环境变量",
      code: 'pm.environment.set("key", "value");',
    },
    {
      id: "var-set",
      label: "设置局部变量",
      code: 'pm.variables.set("key", "value");',
    },
  ],
  post_response: [
    {
      id: "status-200",
      label: "状态码 200 断言",
      code: 'pm.test("状态码为 200", () => {\n  pm.response.to.have.status(200);\n});',
    },
    {
      id: "json-field",
      label: "JSON 字段断言",
      code: 'pm.test("校验响应字段", () => {\n  const data = pm.response.json();\n  pm.expect(data.ok).to.eql(true);\n});',
    },
    {
      id: "extract-env",
      label: "写入环境变量",
      code: 'const data = pm.response.json();\nif (data.token) {\n  pm.environment.set("token", data.token);\n}',
    },
    {
      id: "var-set",
      label: "设置局部变量",
      code: 'pm.variables.set("key", "value");',
    },
  ],
};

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
    placeholder:
      "// 收到响应后执行，例如：pm.test('状态码为 200', () => pm.response.to.have.status(200))",
  },
];

export function ScriptsEditor({ scripts, onChange, fillHeight = false }: ScriptsEditorProps) {
  const editorRefs = useRef<Map<number, CodeEditorHandle>>(new Map());
  const singleScriptFill = fillHeight && scripts.events.length === 1;

  const insertSnippet = (eventIndex: number, code: string) => {
    const handle = editorRefs.current.get(eventIndex);
    if (handle) {
      handle.insertText(code);
      return;
    }
    const existing = scripts.events[eventIndex]?.code ?? "";
    const next = existing ? `${existing}\n${code}` : code;
    onChange(updateScriptEventCode(scripts, eventIndex, next));
  };

  return (
    <div className={`scripts-editor${singleScriptFill ? " fill-height" : ""}`}>
      {STAGES.map(({ stage, label, addLabel, placeholder }) => {
        const entries = scripts.events
          .map((event, index) => ({ event, index }))
          .filter(({ event }) => event.stage === stage);
        const snippets = SCRIPT_SNIPPETS[stage];
        const stageFill = singleScriptFill && entries.length === 1;

        return (
          <section
            className={`script-stage${stageFill ? " fill-height" : ""}`}
            key={stage}
            aria-label={label}
          >
            <div className="script-stage-head">
              <h3>{label}</h3>
              <button
                type="button"
                className="secondary-button small"
                onClick={() => onChange(addScriptEvent(scripts, stage))}
              >
                <Plus size={12} strokeWidth={2} aria-hidden="true" />
                {addLabel}
              </button>
            </div>
            {entries.length === 0 && <p className="muted">暂无{label}</p>}
            {entries.map(({ event, index }, position) => (
              <div
                className={`script-event${stageFill ? " fill-height" : ""}`}
                key={`${stage}-${index}`}
              >
                <div className="script-event-head">
                  <span className="script-event-title">
                    {label} {position + 1}
                  </span>
                  <div className="script-event-actions">
                    <button
                      type="button"
                      className="link-button inline-icon-link"
                      aria-label={`查找${label} ${position + 1}`}
                      onClick={() => editorRefs.current.get(index)?.openSearch()}
                    >
                      <Search size={12} strokeWidth={1.8} aria-hidden="true" />
                      查找
                    </button>
                    <button
                      type="button"
                      className="link-button danger inline-icon-link"
                      aria-label={`删除${label} ${position + 1}`}
                      onClick={() => onChange(removeScriptEvent(scripts, index))}
                    >
                      <Trash2 size={12} strokeWidth={1.8} aria-hidden="true" />
                      删除
                    </button>
                  </div>
                </div>
                <div className="script-snippets-bar" aria-label={`${label}快捷片段`}>
                  <span className="script-snippets-label">快捷片段：</span>
                  {snippets.map((snippet) => (
                    <button
                      key={snippet.id}
                      type="button"
                      className="snippet-chip-button"
                      onClick={() => insertSnippet(index, snippet.code)}
                    >
                      <Plus size={11} strokeWidth={2} aria-hidden="true" />
                      {snippet.label}
                    </button>
                  ))}
                </div>
                <CodeEditor
                  ref={(handle) => {
                    if (handle) editorRefs.current.set(index, handle);
                    else editorRefs.current.delete(index);
                  }}
                  language="javascript"
                  ariaLabel={`${label} ${position + 1}`}
                  value={event.code}
                  placeholder={placeholder}
                  minHeight={140}
                  fillHeight={stageFill}
                  onChange={(nextCode) =>
                    onChange(updateScriptEventCode(scripts, index, nextCode))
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
