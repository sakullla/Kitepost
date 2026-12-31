import { useEffect, useRef } from "react";
import { basicSetup } from "codemirror";
import { json } from "@codemirror/lang-json";
import { EditorState } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import "./styles.css";

const SAMPLE_REQUEST = `{
  "url": "{{baseUrl}}/login",
  "method": "POST",
  "headers": {
    "X-Client": "{{client}}"
  }
}`;

function RequestEditor() {
  const host = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!host.current) {
      return;
    }
    const view = new EditorView({
      state: EditorState.create({
        doc: SAMPLE_REQUEST,
        extensions: [basicSetup, json(), EditorView.editable.of(false)],
      }),
      parent: host.current,
    });
    return () => view.destroy();
  }, []);

  return <div className="editor-host" ref={host} aria-label="请求编辑骨架" />;
}

export default function App() {
  return (
    <main className="app-shell">
      <header className="app-header">
        <div>
          <h1>Kitepost</h1>
          <p>本地优先的开源 API 客户端</p>
        </div>
        <span className="offline-pill">离线本地骨架</span>
      </header>

      <section className="workspace-grid">
        <aside className="sidebar">
          <h2>工作区</h2>
          <ul>
            <li>集合</li>
            <li>历史</li>
            <li>环境</li>
          </ul>
        </aside>
        <section className="editor-panel">
          <h2>请求编辑</h2>
          <RequestEditor />
        </section>
      </section>
    </main>
  );
}
