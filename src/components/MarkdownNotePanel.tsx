import { Fragment, useMemo, useState, type ReactNode } from "react";
import { Eye, FileText, Pencil, X } from "lucide-react";

import {
  parseMarkdown,
  type MarkdownBlock,
  type MarkdownInline,
} from "../utils/markdown";

function renderInlineNodes(nodes: MarkdownInline[], keyPrefix: string): ReactNode[] {
  return nodes.map((node, idx) => {
    const key = `${keyPrefix}-${idx}`;
    switch (node.type) {
      case "text":
        return <Fragment key={key}>{node.text}</Fragment>;
      case "code":
        return (
          <code key={key} className="md-inline-code">
            {node.text}
          </code>
        );
      case "strong":
        return <strong key={key}>{renderInlineNodes(node.children, key)}</strong>;
      case "em":
        return <em key={key}>{renderInlineNodes(node.children, key)}</em>;
      case "del":
        return <del key={key}>{renderInlineNodes(node.children, key)}</del>;
      case "link":
        return (
          <a
            key={key}
            href={node.href}
            target="_blank"
            rel="noopener noreferrer"
            className="md-link"
          >
            {renderInlineNodes(node.children, key)}
          </a>
        );
    }
  });
}

function renderBlockNodes(blocks: MarkdownBlock[], keyPrefix: string): ReactNode[] {
  return blocks.map((block, idx) => {
    const key = `${keyPrefix}-b${idx}`;
    switch (block.type) {
      case "heading": {
        const content = renderInlineNodes(block.children, key);
        if (block.level === 1) return <h1 key={key}>{content}</h1>;
        if (block.level === 2) return <h2 key={key}>{content}</h2>;
        if (block.level === 3) return <h3 key={key}>{content}</h3>;
        if (block.level === 4) return <h4 key={key}>{content}</h4>;
        if (block.level === 5) return <h5 key={key}>{content}</h5>;
        return <h6 key={key}>{content}</h6>;
      }
      case "paragraph":
        return (
          <p key={key}>
            {block.lines.map((line, lineIdx) => (
              <Fragment key={`${key}-l${lineIdx}`}>
                {lineIdx > 0 && <br />}
                {renderInlineNodes(line, `${key}-l${lineIdx}`)}
              </Fragment>
            ))}
          </p>
        );
      case "code":
        return (
          <pre key={key} className="md-code-block" data-lang={block.lang || undefined}>
            <code>{block.code}</code>
          </pre>
        );
      case "blockquote":
        return <blockquote key={key}>{renderBlockNodes(block.blocks, key)}</blockquote>;
      case "list": {
        const ListTag = block.ordered ? "ol" : "ul";
        return (
          <ListTag key={key}>
            {block.items.map((item, itemIdx) => (
              <li key={`${key}-li${itemIdx}`}>
                {renderInlineNodes(item, `${key}-li${itemIdx}`)}
              </li>
            ))}
          </ListTag>
        );
      }
      case "table":
        return (
          <div key={key} className="md-table-wrap">
            <table className="md-table">
              <thead>
                <tr>
                  {block.headers.map((header, hIdx) => (
                    <th key={`${key}-th${hIdx}`}>
                      {renderInlineNodes(header, `${key}-th${hIdx}`)}
                    </th>
                  ))}
                </tr>
              </thead>
              <tbody>
                {block.rows.map((row, rIdx) => (
                  <tr key={`${key}-tr${rIdx}`}>
                    {row.map((cell, cIdx) => (
                      <td key={`${key}-td${rIdx}-${cIdx}`}>
                        {renderInlineNodes(cell, `${key}-td${rIdx}-${cIdx}`)}
                      </td>
                    ))}
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        );
      case "hr":
        return <hr key={key} />;
    }
  });
}

export interface MarkdownNotePanelProps {
  value: string;
  onChange: (value: string) => void;
  label?: string;
  ariaLabel?: string;
  placeholder?: string;
  defaultMode?: "edit" | "preview";
  rows?: number;
  compact?: boolean;
  dataTestId?: string;
  onClose?: () => void;
}

export function MarkdownNotePanel({
  value,
  onChange,
  label = "说明（Markdown）",
  ariaLabel = "请求说明",
  placeholder = "支持 Markdown 语法：标题、列表、表格、代码块与安全链接…",
  defaultMode = "edit",
  rows = 4,
  compact = false,
  dataTestId = "markdown-note-panel",
  onClose,
}: MarkdownNotePanelProps) {
  const [mode, setMode] = useState<"edit" | "preview">(defaultMode);
  const blocks = useMemo(() => parseMarkdown(value), [value]);

  return (
    <div
      className={`md-note-panel${compact ? " compact" : ""}`}
      data-testid={dataTestId}
    >
      <div className="md-note-header">
        <span className="md-note-title">
          <FileText size={13} strokeWidth={1.8} aria-hidden="true" />
          <span>{label}</span>
        </span>
        <div className="md-note-controls">
          <div className="segmented-control md-mode-switch" role="group" aria-label={`${label}模式`}>
            <button
              type="button"
              className={`segmented-option${mode === "edit" ? " active" : ""}`}
              aria-pressed={mode === "edit"}
              onClick={() => setMode("edit")}
            >
              <Pencil size={12} strokeWidth={1.8} aria-hidden="true" />
              编辑
            </button>
            <button
              type="button"
              className={`segmented-option${mode === "preview" ? " active" : ""}`}
              aria-pressed={mode === "preview"}
              onClick={() => setMode("preview")}
            >
              <Eye size={12} strokeWidth={1.8} aria-hidden="true" />
              预览
            </button>
          </div>
          {onClose && (
            <button
              type="button"
              className="icon-ghost-button"
              aria-label="收起说明"
              title="收起说明"
              onClick={onClose}
            >
              <X size={13} strokeWidth={1.8} aria-hidden="true" />
            </button>
          )}
        </div>
      </div>

      {mode === "edit" ? (
        <textarea
          className="md-note-textarea"
          aria-label={ariaLabel}
          rows={rows}
          value={value}
          placeholder={placeholder}
          onChange={(event) => onChange(event.target.value)}
        />
      ) : (
        <div
          className="md-note-preview"
          data-testid="markdown-preview"
          aria-label={`${ariaLabel}预览`}
        >
          {blocks.length === 0 ? (
            <p className="muted md-empty-hint">暂无说明，点击「编辑」添加 Markdown 文档。</p>
          ) : (
            renderBlockNodes(blocks, "md")
          )}
        </div>
      )}
    </div>
  );
}
