/**
 * Pure TypeScript, zero-dependency, XSS-safe Markdown parser for Request,
 * Collection, and Folder descriptions.
 *
 * Security guarantee:
 * - Raw HTML tags (`<script>`, `<img onerror=...>`, `<iframe>`, etc.) are NEVER
 *   interpreted as HTML — they remain literal text tokens rendered safely via
 *   React text nodes (or HTML-escaped if serialized).
 * - Link URLs are strictly allowlisted (`http:`, `https:`, `mailto:`, `#`, `/`).
 *   Any `javascript:`, `data:`, `vbscript:` or control-char-obfuscated scheme
 *   is rejected and rendered as plain text.
 */

export type MarkdownInline =
  | { type: "text"; text: string }
  | { type: "code"; text: string }
  | { type: "strong"; children: MarkdownInline[] }
  | { type: "em"; children: MarkdownInline[] }
  | { type: "del"; children: MarkdownInline[] }
  | { type: "link"; href: string; children: MarkdownInline[] };

export type MarkdownBlock =
  | { type: "heading"; level: 1 | 2 | 3 | 4 | 5 | 6; children: MarkdownInline[] }
  | { type: "paragraph"; lines: MarkdownInline[][] }
  | { type: "code"; lang: string; code: string }
  | { type: "blockquote"; blocks: MarkdownBlock[] }
  | { type: "list"; ordered: boolean; items: MarkdownInline[][] }
  | { type: "table"; headers: MarkdownInline[][]; rows: MarkdownInline[][][] }
  | { type: "hr" };

/**
 * Strictly validate a Markdown link URL against a safe protocol allowlist.
 */
export function isSafeMarkdownUrl(rawUrl: string): boolean {
  const trimmed = rawUrl.trim();
  if (!trimmed) return false;
  // Strip ASCII control characters and whitespace before inspecting scheme
  // so obfuscations like `java\tscript:alert(1)` are caught.
  const normalized = trimmed.replace(/[\u0000-\u0020\u007f]/g, "");
  if (!normalized) return false;
  if (normalized.startsWith("#") || normalized.startsWith("/")) {
    return !normalized.startsWith("//");
  }
  const schemeMatch = /^([A-Za-z][A-Za-z0-9+.-]*):/.exec(normalized);
  if (!schemeMatch) {
    // Reject protocol-relative or ambiguous colon payloads; allow simple relative paths.
    return !normalized.includes(":");
  }
  const scheme = schemeMatch[1].toLowerCase();
  return scheme === "http" || scheme === "https" || scheme === "mailto";
}

export function escapeHtml(input: string): string {
  return input
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

function parseInline(input: string, depth = 0): MarkdownInline[] {
  if (!input) return [];
  if (depth > 8) return [{ type: "text", text: input }];

  const nodes: MarkdownInline[] = [];
  let textBuf = "";
  let i = 0;

  const flushText = () => {
    if (textBuf) {
      nodes.push({ type: "text", text: textBuf });
      textBuf = "";
    }
  };

  while (i < input.length) {
    const ch = input[i];

    // Escaped markdown punctuation
    if (ch === "\\" && i + 1 < input.length && /[\\`*_{}[\]()#+\-.!~|]/.test(input[i + 1])) {
      textBuf += input[i + 1];
      i += 2;
      continue;
    }

    // Inline code: `code`
    if (ch === "`") {
      const closeIdx = input.indexOf("`", i + 1);
      if (closeIdx > i + 1) {
        flushText();
        nodes.push({ type: "code", text: input.slice(i + 1, closeIdx) });
        i = closeIdx + 1;
        continue;
      }
    }

    // Links: [label](url)
    if (ch === "[") {
      const labelClose = input.indexOf("]", i + 1);
      if (labelClose > i && input[labelClose + 1] === "(") {
        const urlClose = input.indexOf(")", labelClose + 2);
        if (urlClose > labelClose + 2) {
          const label = input.slice(i + 1, labelClose);
          const rawUrl = input.slice(labelClose + 2, urlClose).trim();
          flushText();
          if (isSafeMarkdownUrl(rawUrl)) {
            nodes.push({
              type: "link",
              href: rawUrl,
              children: parseInline(label, depth + 1),
            });
          } else {
            // Unsafe scheme: render label cleanly as plain text, never an <a> tag.
            nodes.push({ type: "text", text: label });
          }
          i = urlClose + 1;
          continue;
        }
      }
    }

    // Bold: **text** or __text__
    if (
      (input[i] === "*" && input[i + 1] === "*") ||
      (input[i] === "_" && input[i + 1] === "_")
    ) {
      const marker = input.slice(i, i + 2);
      const closeIdx = input.indexOf(marker, i + 2);
      if (closeIdx > i + 2) {
        flushText();
        nodes.push({
          type: "strong",
          children: parseInline(input.slice(i + 2, closeIdx), depth + 1),
        });
        i = closeIdx + 2;
        continue;
      }
    }

    // Strikethrough: ~~text~~
    if (input[i] === "~" && input[i + 1] === "~") {
      const closeIdx = input.indexOf("~~", i + 2);
      if (closeIdx > i + 2) {
        flushText();
        nodes.push({
          type: "del",
          children: parseInline(input.slice(i + 2, closeIdx), depth + 1),
        });
        i = closeIdx + 2;
        continue;
      }
    }

    // Italic: *text* or _text_
    if ((ch === "*" || ch === "_") && input[i + 1] !== " " && input[i + 1] !== ch) {
      const closeIdx = input.indexOf(ch, i + 1);
      if (closeIdx > i + 1 && input[closeIdx - 1] !== " ") {
        flushText();
        nodes.push({
          type: "em",
          children: parseInline(input.slice(i + 1, closeIdx), depth + 1),
        });
        i = closeIdx + 1;
        continue;
      }
    }

    textBuf += ch;
    i += 1;
  }

  flushText();
  return nodes;
}

function splitTableRow(line: string): string[] {
  let trimmed = line.trim();
  if (trimmed.startsWith("|")) trimmed = trimmed.slice(1);
  if (trimmed.endsWith("|")) trimmed = trimmed.slice(0, -1);
  return trimmed.split("|").map((cell) => cell.trim());
}

function isTableSeparator(line: string): boolean {
  const cells = splitTableRow(line);
  if (cells.length === 0) return false;
  return cells.every((cell) => /^:?-{3,}:?$/.test(cell));
}

function isBlockStarter(line: string): boolean {
  const trimmed = line.trim();
  if (!trimmed) return true;
  if (/^```/.test(trimmed)) return true;
  if (/^#{1,6}\s+/.test(trimmed)) return true;
  if (/^(?:---+|\*\*\*+|___+)$/.test(trimmed)) return true;
  if (/^>\s?/.test(trimmed)) return true;
  if (/^[-*+]\s+/.test(trimmed)) return true;
  if (/^\d+\.\s+/.test(trimmed)) return true;
  return false;
}

/**
 * Parse a Markdown string into a structured block/inline AST.
 */
export function parseMarkdown(source: string): MarkdownBlock[] {
  if (!source.trim()) return [];
  const lines = source.replace(/\r\n?/g, "\n").split("\n");
  const blocks: MarkdownBlock[] = [];
  let i = 0;

  while (i < lines.length) {
    const line = lines[i];
    const trimmed = line.trim();

    if (!trimmed) {
      i += 1;
      continue;
    }

    // Fenced code block ```lang
    const fenceMatch = /^```([^\s`]*)/.exec(trimmed);
    if (fenceMatch) {
      const lang = fenceMatch[1] ?? "";
      const codeLines: string[] = [];
      i += 1;
      while (i < lines.length && !/^```\s*$/.test(lines[i].trim())) {
        codeLines.push(lines[i]);
        i += 1;
      }
      if (i < lines.length) i += 1; // skip closing ```
      blocks.push({ type: "code", lang, code: codeLines.join("\n") });
      continue;
    }

    // Heading # ... ######
    const headingMatch = /^(#{1,6})\s+(.*)$/.exec(trimmed);
    if (headingMatch) {
      const level = headingMatch[1].length as 1 | 2 | 3 | 4 | 5 | 6;
      blocks.push({
        type: "heading",
        level,
        children: parseInline(headingMatch[2].trim()),
      });
      i += 1;
      continue;
    }

    // Horizontal rule
    if (/^(?:---+|\*\*\*+|___+)$/.test(trimmed)) {
      blocks.push({ type: "hr" });
      i += 1;
      continue;
    }

    // Blockquote
    if (/^>\s?/.test(trimmed)) {
      const quoteLines: string[] = [];
      while (i < lines.length && /^>\s?/.test(lines[i].trim())) {
        quoteLines.push(lines[i].trim().replace(/^>\s?/, ""));
        i += 1;
      }
      blocks.push({ type: "blockquote", blocks: parseMarkdown(quoteLines.join("\n")) });
      continue;
    }

    // Table
    if (
      line.includes("|") &&
      i + 1 < lines.length &&
      lines[i + 1].includes("|") &&
      isTableSeparator(lines[i + 1])
    ) {
      const headers = splitTableRow(line).map((cell) => parseInline(cell));
      i += 2;
      const rows: MarkdownInline[][][] = [];
      while (i < lines.length && lines[i].trim() && lines[i].includes("|")) {
        rows.push(splitTableRow(lines[i]).map((cell) => parseInline(cell)));
        i += 1;
      }
      blocks.push({ type: "table", headers, rows });
      continue;
    }

    // Unordered list
    if (/^[-*+]\s+/.test(trimmed)) {
      const items: MarkdownInline[][] = [];
      while (i < lines.length && /^[-*+]\s+/.test(lines[i].trim())) {
        items.push(parseInline(lines[i].trim().replace(/^[-*+]\s+/, "")));
        i += 1;
      }
      blocks.push({ type: "list", ordered: false, items });
      continue;
    }

    // Ordered list
    if (/^\d+\.\s+/.test(trimmed)) {
      const items: MarkdownInline[][] = [];
      while (i < lines.length && /^\d+\.\s+/.test(lines[i].trim())) {
        items.push(parseInline(lines[i].trim().replace(/^\d+\.\s+/, "")));
        i += 1;
      }
      blocks.push({ type: "list", ordered: true, items });
      continue;
    }

    // Paragraph
    const paraLines: MarkdownInline[][] = [];
    while (i < lines.length && lines[i].trim() && (paraLines.length === 0 || !isBlockStarter(lines[i]))) {
      // Stop paragraph if a table starts on the next line
      if (
        paraLines.length > 0 &&
        lines[i].includes("|") &&
        i + 1 < lines.length &&
        isTableSeparator(lines[i + 1])
      ) {
        break;
      }
      paraLines.push(parseInline(lines[i]));
      i += 1;
    }
    blocks.push({ type: "paragraph", lines: paraLines });
  }

  return blocks;
}

function renderInlineHtml(nodes: MarkdownInline[]): string {
  return nodes
    .map((node) => {
      switch (node.type) {
        case "text":
          return escapeHtml(node.text);
        case "code":
          return `<code>${escapeHtml(node.text)}</code>`;
        case "strong":
          return `<strong>${renderInlineHtml(node.children)}</strong>`;
        case "em":
          return `<em>${renderInlineHtml(node.children)}</em>`;
        case "del":
          return `<del>${renderInlineHtml(node.children)}</del>`;
        case "link":
          return `<a href="${escapeHtml(node.href)}" target="_blank" rel="noopener noreferrer">${renderInlineHtml(node.children)}</a>`;
      }
    })
    .join("");
}

/**
 * Render Markdown to strictly escaped, XSS-safe HTML string (useful for
 * unit verification or static export helpers).
 */
export function renderSafeMarkdownHtml(source: string): string {
  const renderBlocks = (blocks: MarkdownBlock[]): string =>
    blocks
      .map((block) => {
        switch (block.type) {
          case "heading":
            return `<h${block.level}>${renderInlineHtml(block.children)}</h${block.level}>`;
          case "paragraph":
            return `<p>${block.lines.map(renderInlineHtml).join("<br />")}</p>`;
          case "code":
            return `<pre><code>${escapeHtml(block.code)}</code></pre>`;
          case "blockquote":
            return `<blockquote>${renderBlocks(block.blocks)}</blockquote>`;
          case "list": {
            const tag = block.ordered ? "ol" : "ul";
            return `<${tag}>${block.items.map((item) => `<li>${renderInlineHtml(item)}</li>`).join("")}</${tag}>`;
          }
          case "table": {
            const head = block.headers.map((h) => `<th>${renderInlineHtml(h)}</th>`).join("");
            const body = block.rows
              .map((row) => `<tr>${row.map((c) => `<td>${renderInlineHtml(c)}</td>`).join("")}</tr>`)
              .join("");
            return `<table><thead><tr>${head}</tr></thead><tbody>${body}</tbody></table>`;
          }
          case "hr":
            return "<hr />";
        }
      })
      .join("\n");

  return renderBlocks(parseMarkdown(source));
}
