import { useCallback, useEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";

import {
  SIDEBAR_DEFAULT_WIDTH,
  SIDEBAR_MAX_WIDTH,
  SIDEBAR_MIN_WIDTH,
  SPLIT_DEFAULT_RATIO,
  SPLIT_MAX_RATIO,
  SPLIT_MIN_RATIO,
  clampSidebarWidth,
  clampSplitRatio,
} from "../theme";
import type { SplitDirection } from "../types";

interface SplitPaneProps {
  direction: SplitDirection;
  ratio: number;
  minRatio?: number;
  maxRatio?: number;
  first: ReactNode;
  second: ReactNode;
  separatorLabel?: string;
  onChangeRatio: (ratio: number) => void;
  onCommitRatio?: (ratio: number) => void;
}

export function SplitPane({
  direction,
  ratio,
  minRatio = SPLIT_MIN_RATIO,
  maxRatio = SPLIT_MAX_RATIO,
  first,
  second,
  separatorLabel = "调整请求与响应分栏比例",
  onChangeRatio,
  onCommitRatio,
}: SplitPaneProps) {
  const containerRef = useRef<HTMLDivElement>(null);
  const [dragging, setDragging] = useState(false);
  const latestRatioRef = useRef(ratio);
  latestRatioRef.current = ratio;
  const activeDragRef = useRef(false);
  const detachDragRef = useRef<(() => void) | null>(null);

  const clampLocal = useCallback(
    (value: number) => {
      const safe = clampSplitRatio(value);
      return Math.min(maxRatio, Math.max(minRatio, safe));
    },
    [maxRatio, minRatio],
  );

  const startDrag = useCallback(
    (startX: number, startY: number) => {
      if (activeDragRef.current) return;
      activeDragRef.current = true;
      setDragging(true);

      const container = containerRef.current;
      const rect = container?.getBoundingClientRect();
      const totalSize =
        direction === "horizontal"
          ? (rect?.width || 1000)
          : (rect?.height || 600);
      const startRatio = latestRatioRef.current;

      const handleMove = (clientX: number, clientY: number) => {
        if (!activeDragRef.current) return;
        const delta = direction === "horizontal" ? clientX - startX : clientY - startY;
        const next = clampLocal(startRatio + delta / Math.max(totalSize, 1));
        latestRatioRef.current = next;
        onChangeRatio(next);
      };

      const onMouseMove = (event: MouseEvent) => handleMove(event.clientX, event.clientY);
      const onPointerMove = (event: PointerEvent) => handleMove(event.clientX, event.clientY);

      const detach = () => {
        window.removeEventListener("mousemove", onMouseMove);
        window.removeEventListener("mouseup", finish);
        window.removeEventListener("pointermove", onPointerMove);
        window.removeEventListener("pointerup", finish);
        window.removeEventListener("pointercancel", finish);
        if (detachDragRef.current === detach) {
          detachDragRef.current = null;
        }
      };

      const finish = () => {
        if (!activeDragRef.current) return;
        activeDragRef.current = false;
        detach();
        setDragging(false);
        onCommitRatio?.(latestRatioRef.current);
      };

      detachDragRef.current = detach;

      window.addEventListener("mousemove", onMouseMove);
      window.addEventListener("mouseup", finish);
      window.addEventListener("pointermove", onPointerMove);
      window.addEventListener("pointerup", finish);
      window.addEventListener("pointercancel", finish);
    },
    [clampLocal, direction, onChangeRatio, onCommitRatio],
  );

  useEffect(() => {
    return () => {
      activeDragRef.current = false;
      detachDragRef.current?.();
    };
  }, []);

  const handleKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    const step = 0.05;
    let next: number | null = null;
    if (direction === "horizontal") {
      if (event.key === "ArrowLeft") next = clampLocal(ratio - step);
      else if (event.key === "ArrowRight") next = clampLocal(ratio + step);
    } else {
      if (event.key === "ArrowUp") next = clampLocal(ratio - step);
      else if (event.key === "ArrowDown") next = clampLocal(ratio + step);
    }
    if (event.key === "Home") next = minRatio;
    else if (event.key === "End") next = maxRatio;
    else if (event.key === "Enter" || event.key === "0") next = SPLIT_DEFAULT_RATIO;

    if (next !== null) {
      event.preventDefault();
      onChangeRatio(next);
      onCommitRatio?.(next);
    }
  };

  const percent = `${(clampLocal(ratio) * 100).toFixed(2)}%`;

  return (
    <div
      ref={containerRef}
      className={`split-pane split-${direction}${dragging ? " dragging" : ""}`}
      data-testid="request-response-split"
      data-direction={direction}
    >
      <div className="split-pane-first" style={{ flexBasis: percent }}>
        {first}
      </div>
      <div
        role="separator"
        tabIndex={0}
        aria-label={separatorLabel}
        aria-orientation={direction === "horizontal" ? "vertical" : "horizontal"}
        aria-valuenow={Math.round(clampLocal(ratio) * 100)}
        aria-valuemin={Math.round(minRatio * 100)}
        aria-valuemax={Math.round(maxRatio * 100)}
        className="split-resizer"
        data-testid="split-resizer"
        onMouseDown={(event) => {
          if (event.button !== 0) return;
          event.preventDefault();
          startDrag(event.clientX, event.clientY);
        }}
        onPointerDown={(event) => {
          if (event.button !== 0) return;
          event.preventDefault();
          startDrag(event.clientX, event.clientY);
        }}
        onDoubleClick={() => {
          onChangeRatio(SPLIT_DEFAULT_RATIO);
          onCommitRatio?.(SPLIT_DEFAULT_RATIO);
        }}
        onKeyDown={handleKeyDown}
      />
      <div className="split-pane-second">{second}</div>
    </div>
  );
}

interface SidebarResizerProps {
  width: number;
  minWidth?: number;
  maxWidth?: number;
  onChangeWidth: (width: number) => void;
  onCommitWidth?: (width: number) => void;
}

export function SidebarResizer({
  width,
  minWidth = SIDEBAR_MIN_WIDTH,
  maxWidth = SIDEBAR_MAX_WIDTH,
  onChangeWidth,
  onCommitWidth,
}: SidebarResizerProps) {
  const [dragging, setDragging] = useState(false);
  const latestWidthRef = useRef(width);
  latestWidthRef.current = width;
  const activeDragRef = useRef(false);
  const detachDragRef = useRef<(() => void) | null>(null);

  const clampLocal = useCallback(
    (value: number) => Math.min(maxWidth, Math.max(minWidth, clampSidebarWidth(value))),
    [maxWidth, minWidth],
  );

  const startDrag = useCallback(
    (startX: number) => {
      if (activeDragRef.current) return;
      activeDragRef.current = true;
      setDragging(true);
      const startWidth = latestWidthRef.current;

      const handleMove = (clientX: number) => {
        if (!activeDragRef.current) return;
        const next = clampLocal(startWidth + (clientX - startX));
        latestWidthRef.current = next;
        onChangeWidth(next);
      };

      const onMouseMove = (event: MouseEvent) => handleMove(event.clientX);
      const onPointerMove = (event: PointerEvent) => handleMove(event.clientX);

      const detach = () => {
        window.removeEventListener("mousemove", onMouseMove);
        window.removeEventListener("mouseup", finish);
        window.removeEventListener("pointermove", onPointerMove);
        window.removeEventListener("pointerup", finish);
        window.removeEventListener("pointercancel", finish);
        if (detachDragRef.current === detach) {
          detachDragRef.current = null;
        }
      };

      const finish = () => {
        if (!activeDragRef.current) return;
        activeDragRef.current = false;
        detach();
        setDragging(false);
        onCommitWidth?.(latestWidthRef.current);
      };

      detachDragRef.current = detach;

      window.addEventListener("mousemove", onMouseMove);
      window.addEventListener("mouseup", finish);
      window.addEventListener("pointermove", onPointerMove);
      window.addEventListener("pointerup", finish);
      window.addEventListener("pointercancel", finish);
    },
    [clampLocal, onChangeWidth, onCommitWidth],
  );

  useEffect(() => {
    return () => {
      activeDragRef.current = false;
      detachDragRef.current?.();
    };
  }, []);

  const handleKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    const step = 16;
    let next: number | null = null;
    if (event.key === "ArrowLeft") next = clampLocal(width - step);
    else if (event.key === "ArrowRight") next = clampLocal(width + step);
    else if (event.key === "Home") next = minWidth;
    else if (event.key === "End") next = maxWidth;
    else if (event.key === "Enter" || event.key === "0") next = SIDEBAR_DEFAULT_WIDTH;

    if (next !== null) {
      event.preventDefault();
      onChangeWidth(next);
      onCommitWidth?.(next);
    }
  };

  return (
    <div
      role="separator"
      tabIndex={0}
      aria-label="调整侧栏宽度"
      aria-orientation="vertical"
      aria-valuenow={width}
      aria-valuemin={minWidth}
      aria-valuemax={maxWidth}
      className={`sidebar-resizer${dragging ? " dragging" : ""}`}
      data-testid="sidebar-resizer"
      onMouseDown={(event) => {
        if (event.button !== 0) return;
        event.preventDefault();
        startDrag(event.clientX);
      }}
      onPointerDown={(event) => {
        if (event.button !== 0) return;
        event.preventDefault();
        startDrag(event.clientX);
      }}
      onDoubleClick={() => {
        onChangeWidth(SIDEBAR_DEFAULT_WIDTH);
        onCommitWidth?.(SIDEBAR_DEFAULT_WIDTH);
      }}
      onKeyDown={handleKeyDown}
    />
  );
}
