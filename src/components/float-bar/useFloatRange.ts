import { useEffect, useMemo, useRef, useState, type WheelEvent } from "react";
import { useRememberedChoice } from "@/components/usage/rememberedChoice";
import type { UsageRangeSelection } from "@/types/usage";

export const FLOAT_RANGES = [
  { id: "all", name: "common.all", hint: "floatBar.rangeAllHint" },
  { id: "today", name: "floatBar.today", hint: "floatBar.rangeTodayHint" },
  { id: "session", name: "floatBar.session", hint: "floatBar.rangeSessionHint" },
] as const;

type RangeMode = (typeof FLOAT_RANGES)[number]["id"];
const SESSION_KEY = "cc_float_session_start";

function initialStart(mode: RangeMode) {
  const now = Math.floor(Date.now() / 1000);
  try {
    const saved = Number(window.sessionStorage.getItem(SESSION_KEY));
    if (Number.isInteger(saved) && saved > 0 && saved <= now) return saved;
  } catch {
    // Storage may be unavailable. Keep this window's in-memory counter.
  }
  return mode === "session" ? now : undefined;
}

export function useFloatRange() {
  const [mode, setMode] = useRememberedChoice<RangeMode>(
    "cc_float_range_mode", FLOAT_RANGES.map((range) => range.id), "today",
  );
  const [start, setStart] = useState(() => initialStart(mode));
  const wheel = useRef({ last: -Infinity, delta: 0, switched: -Infinity });

  useEffect(() => {
    if (start === undefined) return;
    try {
      window.sessionStorage.setItem(SESSION_KEY, String(start));
    } catch {
      // Keep working in memory.
    }
  }, [start]);

  const range = useMemo<UsageRangeSelection>(() => mode === "session"
    ? { preset: "custom", customStartDate: start, liveEndTime: true }
    : { preset: mode }, [mode, start]);
  const index = FLOAT_RANGES.findIndex((item) => item.id === mode);

  // 点击“本次”总是重新计数。滚轮只是切换查看范围，首次进入时才设置起点。
  function select(next: RangeMode, source: "click" | "wheel") {
    if (next === "session" && (source === "click" || start === undefined)) {
      setStart(Math.floor(Date.now() / 1000));
    }
    setMode(next);
  }

  function onWheel(event: WheelEvent) {
    if (event.ctrlKey || event.metaKey || event.altKey || event.shiftKey ||
        Math.abs(event.deltaX) >= Math.abs(event.deltaY)) return;
    const now = performance.now();
    const state = wheel.current;
    const delta = event.deltaY * (event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? 100 : 1);
    if (now - state.last > 160 || state.delta * delta < 0) state.delta = 0;
    state.last = now;
    if (now - state.switched < 150) return;
    state.delta += delta;
    if (Math.abs(state.delta) < 36) return;
    const next = (index + Math.sign(state.delta) + FLOAT_RANGES.length) % FLOAT_RANGES.length;
    state.delta = 0;
    state.switched = now;
    select(FLOAT_RANGES[next].id, "wheel");
  }

  return { selected: FLOAT_RANGES[index], range, start, select, onWheel };
}
