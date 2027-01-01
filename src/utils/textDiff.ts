/**
 * Pure TypeScript line-based text diff utility for session response comparison.
 * Supports both inline (unified) and side-by-side rendering with bounded
 * worst-case time/memory for large responses.
 */

export type DiffLineKind = "equal" | "add" | "remove";

export interface DiffLine {
  kind: DiffLineKind;
  leftLineNo: number | null;
  rightLineNo: number | null;
  text: string;
}

export interface SideBySideCell {
  lineNo: number | null;
  text: string;
  kind: "equal" | "add" | "remove" | "empty";
}

export interface SideBySideRow {
  left: SideBySideCell;
  right: SideBySideCell;
}

export interface TextDiffResult {
  lines: DiffLine[];
  rows: SideBySideRow[];
  added: number;
  removed: number;
  unchanged: number;
  truncated: boolean;
}

const MAX_LCS_CELLS = 1_200_000;
const MAX_LINES_PER_SIDE = 4_000;

function splitLines(text: string): string[] {
  if (text === "") return [];
  return text.replace(/\r\n?/g, "\n").split("\n");
}

function buildSideBySideRows(lines: DiffLine[]): SideBySideRow[] {
  const rows: SideBySideRow[] = [];
  let i = 0;

  while (i < lines.length) {
    const line = lines[i];
    if (line.kind === "equal") {
      rows.push({
        left: { lineNo: line.leftLineNo, text: line.text, kind: "equal" },
        right: { lineNo: line.rightLineNo, text: line.text, kind: "equal" },
      });
      i += 1;
      continue;
    }

    const removedBlock: DiffLine[] = [];
    const addedBlock: DiffLine[] = [];
    while (i < lines.length && lines[i].kind !== "equal") {
      if (lines[i].kind === "remove") removedBlock.push(lines[i]);
      else addedBlock.push(lines[i]);
      i += 1;
    }

    const pairCount = Math.max(removedBlock.length, addedBlock.length);
    for (let p = 0; p < pairCount; p += 1) {
      const rem = removedBlock[p];
      const add = addedBlock[p];
      rows.push({
        left: rem
          ? { lineNo: rem.leftLineNo, text: rem.text, kind: "remove" }
          : { lineNo: null, text: "", kind: "empty" },
        right: add
          ? { lineNo: add.rightLineNo, text: add.text, kind: "add" }
          : { lineNo: null, text: "", kind: "empty" },
      });
    }
  }

  return rows;
}

export function computeTextDiff(leftText: string, rightText: string): TextDiffResult {
  const rawLeft = splitLines(leftText);
  const rawRight = splitLines(rightText);

  let truncated = false;
  const left = rawLeft.length > MAX_LINES_PER_SIDE ? ((truncated = true), rawLeft.slice(0, MAX_LINES_PER_SIDE)) : rawLeft;
  const right = rawRight.length > MAX_LINES_PER_SIDE ? ((truncated = true), rawRight.slice(0, MAX_LINES_PER_SIDE)) : rawRight;

  // Trim identical prefix & suffix before running DP for speed.
  let prefix = 0;
  const minLen = Math.min(left.length, right.length);
  while (prefix < minLen && left[prefix] === right[prefix]) {
    prefix += 1;
  }

  let suffix = 0;
  while (
    suffix < minLen - prefix &&
    left[left.length - 1 - suffix] === right[right.length - 1 - suffix]
  ) {
    suffix += 1;
  }

  const midLeft = left.slice(prefix, left.length - suffix);
  const midRight = right.slice(prefix, right.length - suffix);

  const lines: DiffLine[] = [];

  for (let i = 0; i < prefix; i += 1) {
    lines.push({
      kind: "equal",
      leftLineNo: i + 1,
      rightLineNo: i + 1,
      text: left[i],
    });
  }

  const m = midLeft.length;
  const n = midRight.length;

  if (m === 0) {
    for (let j = 0; j < n; j += 1) {
      lines.push({
        kind: "add",
        leftLineNo: null,
        rightLineNo: prefix + j + 1,
        text: midRight[j],
      });
    }
  } else if (n === 0) {
    for (let i = 0; i < m; i += 1) {
      lines.push({
        kind: "remove",
        leftLineNo: prefix + i + 1,
        rightLineNo: null,
        text: midLeft[i],
      });
    }
  } else if (m * n <= MAX_LCS_CELLS) {
    // Standard LCS dynamic programming on the middle differing slice.
    const cols = n + 1;
    const dp = new Uint32Array((m + 1) * cols);

    for (let i = m - 1; i >= 0; i -= 1) {
      const rowOffset = i * cols;
      const nextRowOffset = (i + 1) * cols;
      for (let j = n - 1; j >= 0; j -= 1) {
        if (midLeft[i] === midRight[j]) {
          dp[rowOffset + j] = dp[nextRowOffset + j + 1] + 1;
        } else {
          const down = dp[nextRowOffset + j];
          const rightVal = dp[rowOffset + j + 1];
          dp[rowOffset + j] = down >= rightVal ? down : rightVal;
        }
      }
    }

    let i = 0;
    let j = 0;
    while (i < m && j < n) {
      if (midLeft[i] === midRight[j]) {
        lines.push({
          kind: "equal",
          leftLineNo: prefix + i + 1,
          rightLineNo: prefix + j + 1,
          text: midLeft[i],
        });
        i += 1;
        j += 1;
      } else if (dp[(i + 1) * cols + j] >= dp[i * cols + j + 1]) {
        lines.push({
          kind: "remove",
          leftLineNo: prefix + i + 1,
          rightLineNo: null,
          text: midLeft[i],
        });
        i += 1;
      } else {
        lines.push({
          kind: "add",
          leftLineNo: null,
          rightLineNo: prefix + j + 1,
          text: midRight[j],
        });
        j += 1;
      }
    }
    while (i < m) {
      lines.push({
        kind: "remove",
        leftLineNo: prefix + i + 1,
        rightLineNo: null,
        text: midLeft[i],
      });
      i += 1;
    }
    while (j < n) {
      lines.push({
        kind: "add",
        leftLineNo: null,
        rightLineNo: prefix + j + 1,
        text: midRight[j],
      });
      j += 1;
    }
  } else {
    // Fallback for very large differing slices: replace block cleanly without hanging.
    for (let i = 0; i < m; i += 1) {
      lines.push({
        kind: "remove",
        leftLineNo: prefix + i + 1,
        rightLineNo: null,
        text: midLeft[i],
      });
    }
    for (let j = 0; j < n; j += 1) {
      lines.push({
        kind: "add",
        leftLineNo: null,
        rightLineNo: prefix + j + 1,
        text: midRight[j],
      });
    }
  }

  for (let s = 0; s < suffix; s += 1) {
    const leftIdx = left.length - suffix + s;
    const rightIdx = right.length - suffix + s;
    lines.push({
      kind: "equal",
      leftLineNo: leftIdx + 1,
      rightLineNo: rightIdx + 1,
      text: left[leftIdx],
    });
  }

  let added = 0;
  let removed = 0;
  let unchanged = 0;
  for (const line of lines) {
    if (line.kind === "add") added += 1;
    else if (line.kind === "remove") removed += 1;
    else unchanged += 1;
  }

  return {
    lines,
    rows: buildSideBySideRows(lines),
    added,
    removed,
    unchanged,
    truncated,
  };
}
