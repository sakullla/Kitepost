import { Save, Trash2 } from "lucide-react";

import type { Auth, Collection, Folder, Scripts, Variable } from "../types";
import type { ResolvedVariable } from "../variables";
import { AuthEditor } from "./AuthEditor";
import { VariablesEditor } from "./KeyValueEditor";
import { MarkdownNotePanel } from "./MarkdownNotePanel";
import { ScriptsEditor } from "./ScriptsEditor";

interface ContainerEditorProps {
  kind: "collection" | "folder";
  name: string;
  description: string;
  variables: Variable[];
  auth: Auth;
  scripts: Scripts;
  effectiveAuthValue?: Auth;
  inheritLabel?: string;
  variableScope?: Map<string, ResolvedVariable>;
  dirty?: boolean;
  onChangeName: (name: string) => void;
  onChangeDescription: (description: string) => void;
  onChangeVariables: (variables: Variable[]) => void;
  onChangeAuth: (auth: Auth) => void;
  onChangeScripts: (scripts: Scripts) => void;
  onSave: () => void;
  onDelete?: () => void;
}

export function ContainerEditor(props: ContainerEditorProps) {
  const {
    kind,
    name,
    description,
    variables,
    auth,
    scripts,
    effectiveAuthValue,
    inheritLabel,
    variableScope,
    dirty,
    onChangeName,
    onChangeDescription,
    onChangeVariables,
    onChangeAuth,
    onChangeScripts,
    onSave,
    onDelete,
  } = props;

  return (
    <section className="container-editor" aria-label={kind === "collection" ? "集合设置" : "文件夹设置"}>
      <div className="editor-header">
        <h2>{kind === "collection" ? "集合设置" : "文件夹设置"}</h2>
        <div className="button-row">
          <button type="button" className="primary-button" onClick={onSave}>
            <Save size={14} strokeWidth={1.85} aria-hidden="true" />
            {kind === "collection" ? "保存集合" : "保存文件夹"}
          </button>
          {onDelete && (
            <button
              type="button"
              className="secondary-button danger-outline"
              onClick={onDelete}
            >
              <Trash2 size={14} strokeWidth={1.8} aria-hidden="true" />
              {kind === "collection" ? "删除集合" : "删除文件夹"}
            </button>
          )}
          {dirty && <span className="dirty-pill">未保存修改</span>}
        </div>
      </div>

      <label className="field">
        <span>名称</span>
        <input aria-label="容器名称" value={name} onChange={(event) => onChangeName(event.target.value)} />
      </label>

      <MarkdownNotePanel
        value={description}
        onChange={onChangeDescription}
        label={kind === "collection" ? "集合说明（Markdown）" : "文件夹说明（Markdown）"}
        ariaLabel="容器描述"
        rows={3}
        dataTestId="container-markdown-panel"
      />

      <section className="editor-section">
        <h3>变量</h3>
        <VariablesEditor variables={variables} onChange={onChangeVariables} />
      </section>

      <section className="editor-section">
        <h3>鉴权</h3>
        <AuthEditor
          auth={auth}
          onChange={onChangeAuth}
          effective={effectiveAuthValue}
          inheritLabel={inheritLabel}
          variableScope={variableScope}
        />
      </section>

      <section className="editor-section">
        <h3>脚本</h3>
        <ScriptsEditor scripts={scripts} onChange={onChangeScripts} />
      </section>
    </section>
  );
}

// Keep the structural types referenced for consumers building drafts.
export type ContainerDraft = Pick<
  Collection | Folder,
  "name" | "description" | "variables" | "auth" | "scripts"
>;
