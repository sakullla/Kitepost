import {
  autocompletion,
  closeBrackets,
  closeBracketsKeymap,
  completionKeymap,
  type CompletionContext,
  type CompletionResult,
} from "@codemirror/autocomplete";
import { defaultKeymap, history, historyKeymap } from "@codemirror/commands";
import { javascript } from "@codemirror/lang-javascript";
import { json } from "@codemirror/lang-json";
import {
  HighlightStyle,
  StreamLanguage,
  bracketMatching,
  codeFolding,
  foldGutter,
  foldKeymap,
  indentOnInput,
  syntaxHighlighting,
  type StreamParser,
} from "@codemirror/language";
import {
  highlightSelectionMatches,
  openSearchPanel,
  search,
  searchKeymap,
} from "@codemirror/search";
import {
  Compartment,
  EditorState,
  RangeSetBuilder,
  StateEffect,
  type Extension,
} from "@codemirror/state";
import {
  Decoration,
  EditorView,
  ViewPlugin,
  drawSelection,
  highlightActiveLine,
  highlightActiveLineGutter,
  highlightSpecialChars,
  keymap,
  lineNumbers,
  placeholder as cmPlaceholder,
  type DecorationSet,
  type ViewUpdate,
} from "@codemirror/view";
import { tags } from "@lezer/highlight";
import {
  forwardRef,
  useEffect,
  useImperativeHandle,
  useMemo,
  useRef,
  useState,
} from "react";

import {
  classifyVariableToken,
  filterDynamicVariables,
  filterScopeVariables,
  findCompletionTrigger,
  getSafePreviewValue,
  parseTemplateTokens,
  sourceKindShortLabel,
  type ResolvedVariable,
} from "../variables";
import {
  VariablePreviewPopover,
  claimActiveVariablePopover,
  computeFixedPopoverStyle,
  releaseActiveVariablePopover,
  type PopoverAnchorRect,
} from "./VariableInput";

const EDITOR_DEFAULT_KEYMAP = defaultKeymap.filter(
  (binding) => binding.key !== "Mod-Enter" && binding.mac !== "Mod-Enter",
);

export type CodeLanguage =
  | "json"
  | "javascript"
  | "xml"
  | "html"
  | "http"
  | "shell"
  | "python"
  | "go"
  | "rust"
  | "text";

export function languageFromContentType(contentType?: string | null): CodeLanguage {
  const mime = (contentType ?? "").split(";")[0].trim().toLowerCase();
  if (!mime) return "text";
  if (mime === "application/json" || mime.endsWith("+json") || mime.includes("json")) {
    return "json";
  }
  if (mime.includes("javascript") || mime.includes("ecmascript")) {
    return "javascript";
  }
  if (mime === "text/html" || mime === "application/xhtml+xml" || mime.includes("html")) {
    return "html";
  }
  if (
    mime === "application/xml" ||
    mime === "text/xml" ||
    mime === "image/svg+xml" ||
    mime.endsWith("+xml")
  ) {
    return "xml";
  }
  return "text";
}

// --- Zero-dependency StreamLanguage parsers (XML/HTML, HTTP, Shell, Py/Go/Rust) ---

interface XmlState {
  inComment: boolean;
  inTag: boolean;
  quote: string | null;
}

const xmlHtmlParser: StreamParser<XmlState> = {
  startState: () => ({ inComment: false, inTag: false, quote: null }),
  token(stream, state) {
    if (state.inComment) {
      if (stream.match("-->")) {
        state.inComment = false;
        return "comment";
      }
      stream.next();
      return "comment";
    }
    if (state.quote) {
      while (!stream.eol()) {
        const ch = stream.next();
        if (ch === state.quote) {
          state.quote = null;
          break;
        }
      }
      return "string";
    }
    if (stream.match("<!--")) {
      state.inComment = true;
      return "comment";
    }
    if (stream.match(/^<!\[CDATA\[[\s\S]*?\]\]>/)) {
      return "string";
    }
    if (stream.match(/^<!DOCTYPE[^>]*>/i)) {
      return "meta";
    }
    if (stream.match(/^<\/?[A-Za-z_][\w:.-]*/)) {
      state.inTag = true;
      return "tagName";
    }
    if (state.inTag) {
      if (stream.eatSpace()) return null;
      if (stream.match("/>") || stream.eat(">")) {
        state.inTag = false;
        return "angleBracket";
      }
      if (stream.eat("=")) return "operator";
      const ch = stream.peek();
      if (ch === '"' || ch === "'") {
        state.quote = stream.next() ?? null;
        return "string";
      }
      if (stream.match(/^[A-Za-z_:][\w:.-]*/)) {
        return "attributeName";
      }
      stream.next();
      return null;
    }
    if (stream.match(/^&[#A-Za-z0-9]+;/)) {
      return "atom";
    }
    stream.next();
    return null;
  },
};

interface HttpState {
  inBody: boolean;
  line: number;
}

const httpParser: StreamParser<HttpState> = {
  startState: () => ({ inBody: false, line: 0 }),
  token(stream, state) {
    if (stream.sol()) {
      state.line += 1;
      if (stream.eol()) {
        state.inBody = true;
        return null;
      }
      if (!state.inBody) {
        if (
          state.line === 1 &&
          stream.match(/^(?:GET|POST|PUT|PATCH|DELETE|HEAD|OPTIONS|HTTP\/[0-9.]+)/)
        ) {
          return "keyword";
        }
        if (stream.match(/^[A-Za-z0-9-]+(?=:)/)) {
          return "propertyName";
        }
      }
    }
    if (!state.inBody && stream.eat(":")) {
      return "operator";
    }
    if (stream.match(/^HTTP\/[0-9.]+/)) {
      return "keyword";
    }
    if (stream.match(/^"(?:[^"\\]|\\.)*"/)) {
      return "string";
    }
    if (stream.match(/^\d+/)) {
      return "number";
    }
    stream.next();
    return null;
  },
};

function makeKeywordParser(config: {
  keywords: Set<string>;
  atoms: Set<string>;
  lineComment: string;
  blockComment?: boolean;
  flags?: boolean;
}): StreamParser<{ inBlockComment: boolean }> {
  return {
    startState: () => ({ inBlockComment: false }),
    token(stream, state) {
      if (state.inBlockComment) {
        if (stream.match("*/")) {
          state.inBlockComment = false;
        } else {
          stream.next();
        }
        return "comment";
      }
      if (stream.eatSpace()) return null;
      if (config.lineComment && stream.match(config.lineComment)) {
        stream.skipToEnd();
        return "comment";
      }
      if (config.blockComment && stream.match("/*")) {
        state.inBlockComment = true;
        return "comment";
      }
      if (stream.match(/^"(?:[^"\\]|\\.)*"/) || stream.match(/^'(?:[^'\\]|\\.)*'/) || stream.match(/^`[^`]*`/)) {
        return "string";
      }
      if (config.flags && stream.match(/^--?[A-Za-z0-9_-]+/)) {
        return "attributeName";
      }
      if (stream.match(/^(?:0x[0-9a-fA-F]+|\d+(?:\.\d+)?)/)) {
        return "number";
      }
      if (stream.match(/^[A-Za-z_][\w]*/)) {
        const word = stream.current();
        if (config.keywords.has(word)) return "keyword";
        if (config.atoms.has(word)) return "atom";
        return null;
      }
      stream.next();
      return null;
    },
  };
}

const xmlLangExtension = StreamLanguage.define(xmlHtmlParser);
const httpLangExtension = StreamLanguage.define(httpParser);
const shellLangExtension = StreamLanguage.define(
  makeKeywordParser({
    keywords: new Set(["curl", "export", "if", "then", "fi", "echo"]),
    atoms: new Set(["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"]),
    lineComment: "#",
    flags: true,
  }),
);
const pythonLangExtension = StreamLanguage.define(
  makeKeywordParser({
    keywords: new Set([
      "import",
      "from",
      "as",
      "def",
      "return",
      "with",
      "open",
      "if",
      "else",
      "for",
      "in",
      "print",
      "and",
      "or",
      "not",
    ]),
    atoms: new Set(["True", "False", "None"]),
    lineComment: "#",
  }),
);
const goLangExtension = StreamLanguage.define(
  makeKeywordParser({
    keywords: new Set([
      "package",
      "import",
      "func",
      "var",
      "const",
      "if",
      "else",
      "defer",
      "return",
      "err",
      "for",
      "range",
      "type",
      "struct",
    ]),
    atoms: new Set(["true", "false", "nil"]),
    lineComment: "//",
    blockComment: true,
  }),
);
const rustLangExtension = StreamLanguage.define(
  makeKeywordParser({
    keywords: new Set([
      "use",
      "async",
      "fn",
      "let",
      "mut",
      "await",
      "return",
      "if",
      "else",
      "match",
      "pub",
      "struct",
      "impl",
      "Result",
      "Ok",
      "Err",
    ]),
    atoms: new Set(["true", "false", "Some", "None"]),
    lineComment: "//",
    blockComment: true,
  }),
);

function resolveLanguageExtension(language: CodeLanguage): Extension {
  switch (language) {
    case "json":
      return json();
    case "javascript":
      return javascript();
    case "xml":
    case "html":
      return xmlLangExtension;
    case "http":
      return httpLangExtension;
    case "shell":
      return shellLangExtension;
    case "python":
      return pythonLangExtension;
    case "go":
      return goLangExtension;
    case "rust":
      return rustLangExtension;
    case "text":
    default:
      return [];
  }
}

const kitepostHighlightStyle = HighlightStyle.define([
  { tag: [tags.keyword, tags.controlKeyword, tags.definitionKeyword], color: "var(--cm-syntax-keyword)", fontWeight: "600" },
  { tag: [tags.string, tags.special(tags.string)], color: "var(--cm-syntax-string)" },
  { tag: [tags.number, tags.integer, tags.float], color: "var(--cm-syntax-number)" },
  { tag: [tags.propertyName, tags.labelName], color: "var(--cm-syntax-property)" },
  { tag: [tags.comment, tags.lineComment, tags.blockComment], color: "var(--cm-syntax-comment)", fontStyle: "italic" },
  { tag: [tags.bool, tags.null, tags.atom], color: "var(--cm-syntax-atom)", fontWeight: "500" },
  { tag: [tags.tagName, tags.angleBracket], color: "var(--cm-syntax-tag)" },
  { tag: [tags.attributeName], color: "var(--cm-syntax-attr)" },
  { tag: [tags.operator, tags.punctuation], color: "var(--cm-syntax-operator)" },
  { tag: [tags.variableName, tags.function(tags.variableName)], color: "var(--cm-syntax-variable)" },
  { tag: [tags.meta], color: "var(--cm-syntax-comment)" },
]);

function createThemeExtension(
  isDark: boolean,
  minHeight: number,
  maxHeight?: number,
  fillHeight = false,
): Extension {
  return EditorView.theme(
    {
      "&": {
        backgroundColor: "var(--cm-bg)",
        color: "var(--text-code)",
        border: "1px solid var(--border)",
        borderRadius: "var(--radius-sm)",
        fontFamily: "var(--mono-font)",
        fontSize: "12.5px",
        lineHeight: "1.55",
        ...(fillHeight
          ? {
              height: "100%",
              flex: "1 1 0",
              minHeight: `${minHeight}px`,
              display: "flex",
              flexDirection: "column",
            }
          : {}),
      },
      "&.cm-focused": {
        outline: "none",
        borderColor: "var(--accent)",
        boxShadow: "0 0 0 2px var(--focus-ring)",
      },
      ".cm-scroller": {
        minHeight: fillHeight ? "0" : `${minHeight}px`,
        maxHeight: fillHeight ? "none" : maxHeight ? `${maxHeight}px` : "420px",
        ...(fillHeight ? { flex: "1 1 0" } : {}),
        overflow: "auto",
        fontFamily: "var(--mono-font)",
      },
      ".cm-content": {
        padding: "8px 0",
        caretColor: "var(--accent)",
      },
      ".cm-line": {
        padding: "0 10px",
      },
      ".cm-gutters": {
        backgroundColor: "var(--cm-gutter-bg)",
        color: "var(--cm-gutter-fg)",
        borderRight: "1px solid var(--border-subtle)",
        userSelect: "none",
      },
      ".cm-activeLine": {
        backgroundColor: "var(--cm-active-line)",
      },
      ".cm-activeLineGutter": {
        backgroundColor: "var(--cm-active-line)",
        color: "var(--text-primary)",
      },
      ".cm-selectionBackground, &.cm-focused .cm-selectionBackground, ::selection": {
        backgroundColor: "var(--cm-selection)",
      },
      ".cm-cursor, .cm-dropCursor": {
        borderLeftColor: "var(--accent)",
      },
      ".cm-foldGutter .cm-gutterElement": {
        padding: "0 4px",
        cursor: "pointer",
      },
      ".cm-panels": {
        backgroundColor: "var(--bg-subtle)",
        color: "var(--text-primary)",
        borderTop: "1px solid var(--border)",
      },
      ".cm-panels.cm-panels-top": {
        borderBottom: "1px solid var(--border)",
        borderTop: "none",
      },
      ".cm-search": {
        display: "flex",
        flexWrap: "wrap",
        gap: "6px",
        alignItems: "center",
        padding: "6px 8px",
        fontSize: "12px",
      },
      ".cm-search input, .cm-search button": {
        fontSize: "12px",
        borderRadius: "4px",
      },
      ".cm-tooltip": {
        backgroundColor: "var(--bg-elevated)",
        border: "1px solid var(--border-strong)",
        color: "var(--text-primary)",
        borderRadius: "var(--radius-sm)",
        boxShadow: "var(--shadow-md)",
      },
      ".cm-tooltip-autocomplete ul li[aria-selected]": {
        backgroundColor: "var(--accent-soft)",
        color: "var(--accent)",
      },
      ".cm-placeholder": {
        color: "var(--text-muted)",
      },
      ".cm-var-resolved": {
        backgroundColor: "var(--var-resolved-bg)",
        color: "var(--var-resolved-fg)",
        borderRadius: "3px",
        padding: "0 2px",
      },
      ".cm-var-secret": {
        backgroundColor: "var(--var-secret-bg)",
        color: "var(--var-secret-fg)",
        borderRadius: "3px",
        padding: "0 2px",
      },
      ".cm-var-dynamic": {
        backgroundColor: "var(--var-dynamic-bg)",
        color: "var(--var-dynamic-fg)",
        borderRadius: "3px",
        padding: "0 2px",
      },
      ".cm-var-missing": {
        backgroundColor: "var(--var-missing-bg)",
        color: "var(--var-missing-fg)",
        borderRadius: "3px",
        padding: "0 2px",
        textDecoration: "underline wavy var(--var-missing-fg)",
      },
    },
    { dark: isDark },
  );
}

const refreshVariablesEffect = StateEffect.define<null>();

function createVariableHighlighter(
  scopeRef: React.MutableRefObject<Map<string, ResolvedVariable> | undefined>,
): Extension {
  const buildDecorations = (view: EditorView): DecorationSet => {
    const scope = scopeRef.current;
    if (!scope) return Decoration.none;
    const builder = new RangeSetBuilder<Decoration>();
    for (const { from, to } of view.visibleRanges) {
      const slice = view.state.doc.sliceString(from, to);
      const tokens = parseTemplateTokens(slice);
      for (const token of tokens) {
        if (token.type !== "variable" || !token.name) continue;
        const classified = classifyVariableToken(token.name, scope);
        const cls =
          classified.status === "missing"
            ? "cm-var-missing"
            : classified.status === "secret"
              ? "cm-var-secret"
              : classified.status === "dynamic"
                ? "cm-var-dynamic"
                : "cm-var-resolved";
        builder.add(
          from + token.start,
          from + token.end,
          Decoration.mark({
            class: cls,
            attributes: {
              "data-testid": `var-token-${token.name}`,
              "data-var-name": token.name,
              "data-var-status": classified.status,
              "data-var-secret": classified.secret ? "true" : "false",
            },
          }),
        );
      }
    }
    return builder.finish();
  };

  return ViewPlugin.fromClass(
    class {
      decorations: DecorationSet;
      constructor(view: EditorView) {
        this.decorations = buildDecorations(view);
      }
      update(update: ViewUpdate) {
        if (
          update.docChanged ||
          update.viewportChanged ||
          update.transactions.some((tr) =>
            tr.effects.some((effect) => effect.is(refreshVariablesEffect)),
          )
        ) {
          this.decorations = buildDecorations(update.view);
        }
      }
    },
    { decorations: (plugin) => plugin.decorations },
  );
}

function readIsDarkTheme(): boolean {
  if (typeof document === "undefined") return false;
  return document.documentElement.dataset.theme === "dark";
}

export interface CodeEditorHandle {
  insertText: (snippet: string) => void;
  focus: () => void;
  openSearch: () => void;
  getView: () => EditorView | null;
}

export interface CodeEditorProps {
  value: string;
  onChange?: (value: string) => void;
  language?: CodeLanguage;
  ariaLabel: string;
  placeholder?: string;
  readOnly?: boolean;
  lineWrap?: boolean;
  minHeight?: number;
  maxHeight?: number;
  fillHeight?: boolean;
  className?: string;
  variableScope?: Map<string, ResolvedVariable>;
  onAddMissingVariable?: (name: string, target: "environment" | "collection") => void;
  canAddToEnvironment?: boolean;
  canAddToCollection?: boolean;
  dataTestId?: string;
  onFocus?: () => void;
  onBlur?: () => void;
}

export const CodeEditor = forwardRef<CodeEditorHandle, CodeEditorProps>(function CodeEditor(
  {
    value,
    onChange,
    language = "text",
    ariaLabel,
    placeholder,
    readOnly = false,
    lineWrap = true,
    minHeight = 140,
    maxHeight,
    fillHeight = false,
    className,
    variableScope,
    onAddMissingVariable,
    canAddToEnvironment = true,
    canAddToCollection = false,
    dataTestId,
    onFocus,
    onBlur,
  },
  ref,
) {
  const wrapperRef = useRef<HTMLDivElement>(null);
  const hostRef = useRef<HTMLDivElement>(null);
  const viewRef = useRef<EditorView | null>(null);
  const closePopoverTimerRef = useRef<number | null>(null);
  const onChangeRef = useRef(onChange);
  onChangeRef.current = onChange;
  const onFocusRef = useRef(onFocus);
  onFocusRef.current = onFocus;
  const onBlurRef = useRef(onBlur);
  onBlurRef.current = onBlur;
  const scopeRef = useRef(variableScope);
  scopeRef.current = variableScope;
  const syncingExternalRef = useRef(false);

  const [isDark, setIsDark] = useState<boolean>(readIsDarkTheme);
  const [activeVar, setActiveVar] = useState<{
    name: string;
    popoverStyle: React.CSSProperties;
  } | null>(null);

  const clearCloseTimer = () => {
    if (closePopoverTimerRef.current !== null) {
      window.clearTimeout(closePopoverTimerRef.current);
      closePopoverTimerRef.current = null;
    }
  };

  const scheduleClosePopover = () => {
    clearCloseTimer();
    closePopoverTimerRef.current = window.setTimeout(() => {
      setActiveVar(null);
      closePopoverTimerRef.current = null;
    }, 140);
  };

  const openPopoverForRect = (name: string, anchorRect: PopoverAnchorRect | null) => {
    clearCloseTimer();
    const popoverStyle = computeFixedPopoverStyle(
      anchorRect,
      wrapperRef.current?.getBoundingClientRect() ?? null,
    );
    setActiveVar({ name, popoverStyle });
  };

  const closeOwnPopoverRef = useRef<() => void>(() => undefined);
  closeOwnPopoverRef.current = () => {
    clearCloseTimer();
    setActiveVar(null);
  };
  const stableDismissRef = useRef<() => void>(() => {
    closeOwnPopoverRef.current();
  });

  useEffect(() => {
    const dismiss = stableDismissRef.current;
    if (activeVar) {
      claimActiveVariablePopover(dismiss);
    } else {
      releaseActiveVariablePopover(dismiss);
    }
    return () => releaseActiveVariablePopover(dismiss);
  }, [activeVar]);

  useEffect(() => {
    if (!activeVar) return;
    const handleScrollOrResize = (event: Event) => {
      const target = event.target as HTMLElement | null;
      if (target?.closest?.('[data-testid="variable-preview-popover"]')) return;
      setActiveVar(null);
    };
    window.addEventListener("scroll", handleScrollOrResize, true);
    window.addEventListener("resize", handleScrollOrResize);
    return () => {
      window.removeEventListener("scroll", handleScrollOrResize, true);
      window.removeEventListener("resize", handleScrollOrResize);
    };
  }, [activeVar]);

  useEffect(() => {
    return () => clearCloseTimer();
  }, []);

  const compartmentsRef = useRef<{
    language: Compartment;
    theme: Compartment;
    readOnly: Compartment;
    lineWrap: Compartment;
    placeholder: Compartment;
    aria: Compartment;
    autocomplete: Compartment;
  } | null>(null);

  if (!compartmentsRef.current) {
    compartmentsRef.current = {
      language: new Compartment(),
      theme: new Compartment(),
      readOnly: new Compartment(),
      lineWrap: new Compartment(),
      placeholder: new Compartment(),
      aria: new Compartment(),
      autocomplete: new Compartment(),
    };
  }

  // Observe document data-theme changes so CodeMirror syncs live on light/dark switches.
  useEffect(() => {
    if (typeof document === "undefined") return;
    setIsDark(readIsDarkTheme());
    const observer = new MutationObserver(() => {
      setIsDark(readIsDarkTheme());
    });
    observer.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["data-theme"],
    });
    return () => observer.disconnect();
  }, []);

  const buildAutocompleteExtension = (isReadOnly: boolean): Extension => {
    if (isReadOnly) return [];
    const completionSource = (context: CompletionContext): CompletionResult | null => {
      const scope = scopeRef.current;
      if (!scope) return null;
      const line = context.state.doc.lineAt(context.pos);
      const offsetInLine = context.pos - line.from;
      const trigger = findCompletionTrigger(line.text, offsetInLine);
      if (!trigger) return null;

      const scopeMatches = filterScopeVariables(scope, trigger.query);
      const scopeKeys = new Set(scopeMatches.map((entry) => entry.key));
      const dynamicMatches = filterDynamicVariables(trigger.query).filter(
        (entry) => !scopeKeys.has(entry.key),
      );

      if (scopeMatches.length === 0 && dynamicMatches.length === 0) return null;

      return {
        from: line.from + trigger.start,
        to: line.from + trigger.end,
        options: [
          ...scopeMatches.map((entry) => {
            const preview = getSafePreviewValue(entry);
            return {
              label: `{{${entry.key}}}`,
              displayLabel: entry.key,
              section: "当前作用域变量",
              detail: `${sourceKindShortLabel(entry.sourceKind)}${preview.redacted ? " · 敏感" : ""}`,
              info: preview.redacted ? `${preview.text}（敏感变量）` : preview.text,
              apply: `{{${entry.key}}}`,
            };
          }),
          ...dynamicMatches.map((entry) => ({
            label: `{{${entry.key}}}`,
            displayLabel: entry.key,
            section: "内置动态变量",
            detail: `动态 · ${entry.label}`,
            info: entry.description,
            apply: `{{${entry.key}}}`,
          })),
        ],
      };
    };
    return autocompletion({
      override: [completionSource],
      activateOnTyping: true,
    });
  };

  // Mount CodeMirror EditorView once.
  useEffect(() => {
    const host = hostRef.current;
    const comps = compartmentsRef.current;
    if (!host || !comps) return;

    const extensions: Extension[] = [
      lineNumbers(),
      highlightActiveLineGutter(),
      highlightSpecialChars(),
      history(),
      codeFolding(),
      foldGutter(),
      drawSelection(),
      indentOnInput(),
      bracketMatching(),
      closeBrackets(),
      highlightActiveLine(),
      highlightSelectionMatches(),
      search({ top: true }),
      syntaxHighlighting(kitepostHighlightStyle),
      createVariableHighlighter(scopeRef),
      // Filter Mod-Enter out of defaultKeymap so global Ctrl/⌘+Enter send shortcut is never swallowed.
      keymap.of([
        ...closeBracketsKeymap,
        ...EDITOR_DEFAULT_KEYMAP,
        ...searchKeymap,
        ...historyKeymap,
        ...foldKeymap,
        ...completionKeymap,
      ]),
      comps.language.of(resolveLanguageExtension(language)),
      comps.theme.of(createThemeExtension(isDark, minHeight, maxHeight, fillHeight)),
      comps.readOnly.of([
        EditorState.readOnly.of(readOnly),
        EditorView.editable.of(!readOnly),
      ]),
      comps.lineWrap.of(lineWrap ? EditorView.lineWrapping : []),
      comps.placeholder.of(placeholder ? cmPlaceholder(placeholder) : []),
      comps.aria.of(
        EditorView.contentAttributes.of({
          "aria-label": ariaLabel,
          role: "textbox",
          "aria-multiline": "true",
          ...(readOnly ? { "aria-readonly": "true" } : {}),
        }),
      ),
      comps.autocomplete.of(buildAutocompleteExtension(readOnly)),
      EditorView.updateListener.of((update) => {
        if (update.docChanged && !syncingExternalRef.current) {
          onChangeRef.current?.(update.state.doc.toString());
        }
        if (update.selectionSet && scopeRef.current && update.view.hasFocus) {
          const pos = update.state.selection.main.head;
          const line = update.state.doc.lineAt(pos);
          const offset = pos - line.from;
          const tokens = parseTemplateTokens(line.text);
          const hit = tokens.find(
            (token) =>
              token.type === "variable" &&
              token.name &&
              offset >= token.start &&
              offset <= token.end,
          );
          if (hit?.name) {
            const tokenFrom = line.from + hit.start;
            const tokenTo = line.from + hit.end;
            const startCoords = update.view.coordsAtPos(tokenFrom);
            const endCoords = update.view.coordsAtPos(tokenTo);
            const anchorRect = startCoords
              ? {
                  top: startCoords.top,
                  bottom: endCoords
                    ? Math.max(startCoords.bottom, endCoords.bottom)
                    : startCoords.bottom,
                  left: startCoords.left,
                  right: endCoords
                    ? Math.max(startCoords.right, endCoords.right)
                    : startCoords.right,
                }
              : null;
            openPopoverForRect(hit.name, anchorRect);
          } else {
            setActiveVar(null);
          }
        }
        if (update.focusChanged) {
          if (update.view.hasFocus) onFocusRef.current?.();
          else onBlurRef.current?.();
        }
      }),
    ];

    const state = EditorState.create({
      doc: value,
      extensions,
    });
    const view = new EditorView({ state, parent: host });
    viewRef.current = view;

    return () => {
      view.destroy();
      viewRef.current = null;
    };
    // Intentionally mount once; dynamic props are synced via compartments below.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Sync external value changes into CodeMirror without losing cursor on local edits.
  useEffect(() => {
    const view = viewRef.current;
    if (!view) return;
    const currentDoc = view.state.doc.toString();
    if (currentDoc === value) return;
    syncingExternalRef.current = true;
    try {
      view.dispatch({
        changes: { from: 0, to: currentDoc.length, insert: value },
      });
    } finally {
      syncingExternalRef.current = false;
    }
  }, [value]);

  // Reconfigure compartments when reactive props change.
  useEffect(() => {
    const view = viewRef.current;
    const comps = compartmentsRef.current;
    if (!view || !comps) return;
    view.dispatch({
      effects: comps.language.reconfigure(resolveLanguageExtension(language)),
    });
  }, [language]);

  useEffect(() => {
    const view = viewRef.current;
    const comps = compartmentsRef.current;
    if (!view || !comps) return;
    view.dispatch({
      effects: comps.theme.reconfigure(
        createThemeExtension(isDark, minHeight, maxHeight, fillHeight),
      ),
    });
  }, [fillHeight, isDark, maxHeight, minHeight]);

  useEffect(() => {
    const view = viewRef.current;
    const comps = compartmentsRef.current;
    if (!view || !comps) return;
    view.dispatch({
      effects: [
        comps.readOnly.reconfigure([
          EditorState.readOnly.of(readOnly),
          EditorView.editable.of(!readOnly),
        ]),
        comps.aria.reconfigure(
          EditorView.contentAttributes.of({
            "aria-label": ariaLabel,
            role: "textbox",
            "aria-multiline": "true",
            ...(readOnly ? { "aria-readonly": "true" } : {}),
          }),
        ),
        comps.autocomplete.reconfigure(buildAutocompleteExtension(readOnly)),
      ],
    });
  }, [ariaLabel, readOnly]);

  useEffect(() => {
    const view = viewRef.current;
    const comps = compartmentsRef.current;
    if (!view || !comps) return;
    view.dispatch({
      effects: comps.lineWrap.reconfigure(lineWrap ? EditorView.lineWrapping : []),
    });
  }, [lineWrap]);

  useEffect(() => {
    const view = viewRef.current;
    const comps = compartmentsRef.current;
    if (!view || !comps) return;
    view.dispatch({
      effects: comps.placeholder.reconfigure(placeholder ? cmPlaceholder(placeholder) : []),
    });
  }, [placeholder]);

  useEffect(() => {
    const view = viewRef.current;
    if (!view) return;
    view.dispatch({ effects: refreshVariablesEffect.of(null) });
  }, [variableScope]);

  useImperativeHandle(
    ref,
    () => ({
      insertText(snippet: string) {
        const view = viewRef.current;
        if (!view || readOnly) return;
        const doc = view.state.doc;
        const { from, to } = view.state.selection.main;
        const insertAtEnd = !view.hasFocus && from === 0 && to === 0 && doc.length > 0;
        const targetFrom = insertAtEnd ? doc.length : from;
        const targetTo = insertAtEnd ? doc.length : to;
        const prefix =
          targetFrom > 0 && doc.sliceString(targetFrom - 1, targetFrom) !== "\n" ? "\n" : "";
        const inserted = `${prefix}${snippet}`;
        const nextCursor = targetFrom + inserted.length;
        view.dispatch({
          changes: { from: targetFrom, to: targetTo, insert: inserted },
          selection: { anchor: nextCursor },
        });
        view.focus();
      },
      focus() {
        viewRef.current?.focus();
      },
      openSearch() {
        const view = viewRef.current;
        if (!view) return;
        openSearchPanel(view);
      },
      getView() {
        return viewRef.current;
      },
    }),
    [readOnly],
  );

  const activeClassified = useMemo(() => {
    if (!activeVar || !variableScope) return null;
    return classifyVariableToken(activeVar.name, variableScope);
  }, [activeVar, variableScope]);

  return (
    <div
      ref={wrapperRef}
      className={`code-editor-wrapper${fillHeight ? " fill-height" : ""}${readOnly ? " readonly" : ""}${
        className ? ` ${className}` : ""
      }`}
      data-language={language}
      data-theme={isDark ? "dark" : "light"}
      data-fill-height={fillHeight ? "true" : "false"}
      data-testid={dataTestId}
      onMouseOver={(event) => {
        if (!variableScope) return;
        const target = event.target as HTMLElement | null;
        if (target?.closest?.('[data-testid="variable-preview-popover"]')) {
          clearCloseTimer();
          return;
        }
        const tokenEl = target?.closest?.<HTMLElement>(".code-editor-host [data-var-name]");
        if (tokenEl?.dataset.varName) {
          openPopoverForRect(tokenEl.dataset.varName, tokenEl.getBoundingClientRect());
        } else if (activeVar) {
          scheduleClosePopover();
        }
      }}
      onMouseLeave={() => {
        if (activeVar) {
          scheduleClosePopover();
        }
      }}
      onKeyDown={(event) => {
        if (event.key === "Escape" && activeVar) {
          setActiveVar(null);
        }
      }}
    >
      <div ref={hostRef} className="code-editor-host" />
      {activeClassified && activeVar && (
        <VariablePreviewPopover
          classified={activeClassified}
          onAddMissingVariable={readOnly ? undefined : onAddMissingVariable}
          canAddToEnvironment={canAddToEnvironment}
          canAddToCollection={canAddToCollection}
          onClose={() => setActiveVar(null)}
          onMouseEnter={clearCloseTimer}
          onMouseLeave={scheduleClosePopover}
          style={activeVar.popoverStyle}
        />
      )}
    </div>
  );
});
