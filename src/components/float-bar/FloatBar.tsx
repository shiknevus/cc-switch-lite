import React, { useState, useEffect, useLayoutEffect, useRef, useMemo } from "react";
import { useTranslation } from "react-i18next";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  Coins,
  Cpu,
  Layers,
  SlidersHorizontal,
  Pin,
  PinOff,
  RefreshCw,
  ChevronUp,
} from "lucide-react";
import { useSettings } from "@/hooks/useSettings";
import { useMoneyFormat } from "@/hooks/useMoneyFormat";
import { useUsageEventBridge } from "@/hooks/useUsageEventBridge";
import { useUsageSummary, useUsageSummaryByApp } from "@/lib/query/usage";
import { queryClient, settingsKeys } from "@/lib/query";
import { formatTokensCompact } from "@/components/usage/format";
import { APP_DISPLAY_NAME, AppGlyph } from "@/components/shell/AppGlyph";
import type { AppId } from "@/types";
import type { UsageRangeSelection } from "@/types/usage";
import { usageApi } from "@/lib/api/usage";
import "./FloatBar.css";

const OPEN_DELAY = 60;
const CLOSE_DELAY = 320;
const CLOSE_DURATION = 175;
const WINDOW_MARGIN = 7;
const TOOLS_AND_PADDING = 150;
const PAGE_CONTROL_WIDTH = 55;
const ROW_HEIGHT = 28;
type RangeMode = "all" | "today" | "session";

function Reading({
  icon, value, unit, title,
}: {
  icon: React.ReactNode;
  value: string;
  unit?: string;
  title: string;
}) {
  return (
    <div className="island-reading" data-tauri-drag-region title={title}>
      {icon}
      <span className="island-value">
        {value}
        {unit && <small>{unit}</small>}
      </span>
    </div>
  );
}

export function FloatBar() {
  const { t, i18n } = useTranslation();
  const { settings, autoSaveSettings } = useSettings();
  const { money } = useMoneyFormat();
  useUsageEventBridge();

  // App owns language changes for both windows.
  const currentLang = i18n.language;
  const [visibilityRevision, refreshWindow] = React.useReducer((n: number) => n + 1, 0);

  // 本地即时维护 pinned 状态，避免点击图钉按钮等待 IPC 导致的界面卡死感
  const [pinned, setPinned] = useState<boolean>(
    () => settings?.floatBarPinned ?? false,
  );
  useEffect(() => {
    if (settings?.floatBarPinned !== undefined) {
      setPinned(settings.floatBarPinned);
    }
  }, [settings?.floatBarPinned]);

  const autoHide = settings?.floatBarAutoHide ?? true;
  const [expanded, setExpanded] = useState(false);
  const [isSyncing, setIsSyncing] = useState<boolean>(false);
  const hoverTimer = useRef<number | undefined>(undefined);

  // 统计范围模式：全部(all) / 今日(today) / 本次(session)
  const [rangeMode, setRangeMode] = useState<RangeMode>(() => {
    if (typeof window !== "undefined") {
      try {
        const stored = window.localStorage.getItem("cc_float_range_mode");
        if (stored === "all" || stored === "today" || stored === "session") {
          return stored;
        }
      } catch {}
    }
    return "today";
  });

  // “本次”会话计数的起始时间（秒级 UNIX 时间戳），从选择的那一刻起算
  const [sessionStartTime, setSessionStartTime] = useState<number>(() => {
    if (typeof window !== "undefined") {
      try {
        const stored = window.sessionStorage.getItem("cc_float_session_start");
        if (stored) {
          const parsed = parseInt(stored, 10);
          if (!isNaN(parsed) && parsed > 0) return parsed;
        }
      } catch {}
    }
    return Math.floor(Date.now() / 1000);
  });

  // 格式化本次起始时刻（如 14:25:30）
  const sessionStartTimeFormatted = useMemo(() => {
    if (!sessionStartTime) return "";
    const d = new Date(sessionStartTime * 1000);
    const pad = (n: number) => n.toString().padStart(2, "0");
    return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
  }, [sessionStartTime]);

  // 构造响应式统计范围
  const activeRange = useMemo<UsageRangeSelection>(() => {
    if (rangeMode === "all") {
      return { preset: "all" };
    }
    if (rangeMode === "session") {
      return {
        preset: "custom",
        customStartDate: sessionStartTime,
        liveEndTime: true,
      };
    }
    return { preset: "today" };
  }, [rangeMode, sessionStartTime]);

  // 选择统计范围模式（如果再次点击本次，重置起始时刻为当前并从 0 计数）
  const handleSelectMode = (mode: RangeMode, e?: React.MouseEvent) => {
    e?.stopPropagation();
    if (mode === "session") {
      const nowSec = Math.floor(Date.now() / 1000);
      setSessionStartTime(nowSec);
      try {
        window.sessionStorage.setItem("cc_float_session_start", String(nowSec));
      } catch {}
    }
    setRangeMode(mode);
    try {
      window.localStorage.setItem("cc_float_range_mode", mode);
    } catch {}
  };

  const { data: summary } = useUsageSummary(activeRange);
  const { data: appSummaries } = useUsageSummaryByApp(activeRange);

  // 计算当前范围内的数值
  const totalCostNum = summary ? parseFloat(summary.totalCost) || 0 : 0;
  const totalTokensNum = summary?.realTotalTokens ?? 0;
  const totalReqsNum = summary?.totalRequests ?? 0;

  // 严格从左到右按花费金额降序排列（花费最高排在最左侧）
  const activeApps = useMemo(() => {
    if (!appSummaries) return [];
    return appSummaries
      .map((item) => ({
        appType: item.appType,
        cost: parseFloat(item.summary.totalCost) || 0,
        tokens: item.summary.realTotalTokens,
        requests: item.summary.totalRequests,
      }))
      .filter((item) => item.requests > 0 || item.tokens > 0 || item.cost > 0)
      .sort((a, b) => b.cost - a.cost || b.tokens - a.tokens)
      .slice(0, 4);
  }, [appSummaries]);

  // 根据当前语言确定请求次数单位（中文: 次, 英文: reqs, 日文: 回）
  const activeLang = (currentLang || i18n.language || "zh").toLowerCase();
  const isEn = activeLang.startsWith("en");
  const isJa = activeLang.startsWith("ja");

  const reqUnit = useMemo(() => {
    if (isEn) return "reqs";
    if (isJa) return "回";
    return "次";
  }, [isEn, isJa]);

  // Measure the full row, even when the native window is only as wide as the grip.
  const capsuleRef = useRef<HTMLDivElement>(null);
  const [barWidth, setBarWidth] = useState(0);
  const [availableWidth, setAvailableWidth] = useState(() => window.screen.availWidth);

  useLayoutEffect(() => {
    const row = capsuleRef.current;
    if (!row) return;
    const measure = () => setBarWidth(Math.ceil(row.getBoundingClientRect().width));
    const updateScreen = () => setAvailableWidth(window.screen.availWidth);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(row);
    window.addEventListener("resize", updateScreen);
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", updateScreen);
    };
  }, []);

  // Keep cells intact on narrow displays. Only the metrics wrap to a new page.
  const metricsRef = useRef<HTMLDivElement>(null);
  const [metricsWidth, setMetricsWidth] = useState(0);
  const [pageCount, setPageCount] = useState(1);
  const [page, setPage] = useState(0);
  const maxWidth = Math.max(400, availableWidth - 24 - 2 * WINDOW_MARGIN);
  const paged = metricsWidth + TOOLS_AND_PADDING > maxWidth;
  const rowLimit = maxWidth - TOOLS_AND_PADDING - (paged ? PAGE_CONTROL_WIDTH : 0);
  const currentPage = Math.min(page, pageCount - 1);

  useLayoutEffect(() => {
    const metrics = metricsRef.current;
    if (!metrics) return;
    const measure = () => {
      const widths = Array.from(metrics.children, (el) => el.getBoundingClientRect().width);
      setMetricsWidth(Math.ceil(widths.reduce((sum, w) => sum + w, 0)));
      setPageCount(Math.max(1, Math.round(metrics.offsetHeight / ROW_HEIGHT)));
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(metrics);
    for (const cell of metrics.children) observer.observe(cell);
    return () => observer.disconnect();
  }, [activeApps, rowLimit]);

  useEffect(() => setPage(0), [rangeMode, pageCount]);

  const showBar = expanded || pinned || !autoHide;
  const hasOpened = useRef(false);
  const settingsLoaded = settings !== null;

  useEffect(() => {
    if (!barWidth || !settingsLoaded) return;
    const resize = () => {
      void invoke("set_float_bar_expanded", {
        expanded: showBar,
        pinned,
        customWidth: showBar ? barWidth + 2 * WINDOW_MARGIN : undefined,
      }).catch((err) => console.debug("Float bar resize failed", err));
    };
    // Keep the native surface until the closing animation reaches the grip.
    if (showBar || !hasOpened.current) {
      hasOpened.current = showBar;
      resize();
      return;
    }
    const timer = window.setTimeout(() => {
      hasOpened.current = false;
      resize();
    }, CLOSE_DURATION);
    return () => window.clearTimeout(timer);
  }, [barWidth, showBar, pinned, settingsLoaded, visibilityRevision]);

  // The tray can reopen an existing window at the native default width.
  useEffect(() => {
    const status = listen<boolean>("float-bar-status-changed", ({ payload }) => {
      window.clearTimeout(hoverTimer.current);
      if (payload) refreshWindow();
      else setExpanded(false);
      void queryClient.invalidateQueries({ queryKey: settingsKeys.all });
    });
    const preferences = listen("float-bar-settings-changed", () => {
      void queryClient.invalidateQueries({ queryKey: settingsKeys.all });
    });
    return () => {
      void status.then((unlisten) => unlisten());
      void preferences.then((unlisten) => unlisten());
    };
  }, []);

  useEffect(() => {
    if (pinned) setExpanded(true);
    return () => window.clearTimeout(hoverTimer.current);
  }, [pinned, autoHide]);

  const handleMouseEnter = () => {
    window.clearTimeout(hoverTimer.current);
    if (!showBar) {
      hoverTimer.current = window.setTimeout(() => setExpanded(true), OPEN_DELAY);
    }
  };

  const handleMouseLeave = () => {
    window.clearTimeout(hoverTimer.current);
    if (!pinned && autoHide) {
      hoverTimer.current = window.setTimeout(() => setExpanded(false), CLOSE_DELAY);
    }
  };

  const togglePin = () => {
    setPinned(!pinned);
    void autoSaveSettings({ floatBarPinned: !pinned }).then((saved) => {
      if (!saved) setPinned(pinned);
    });
  };

  // 打开主控制面板
  const handleOpenMain = (e: React.MouseEvent) => {
    e.stopPropagation();
    void invoke("open_main_window_from_float");
  };

  // 立即同步会话日志
  const handleSyncNow = async (e: React.MouseEvent) => {
    e.stopPropagation();
    if (isSyncing) return;
    setIsSyncing(true);
    try {
      await usageApi.syncSessionUsage();
    } catch (err) {
      console.warn("Manual sync from float bar failed:", err);
    } finally {
      setTimeout(() => {
        setIsSyncing(false);
      }, 600);
    }
  };

  // 隐藏/关闭悬浮栏：立即响应隐藏，绝无任何等待
  const handleHideBar = (e: React.MouseEvent) => {
    e.stopPropagation();
    try {
      const win = getCurrentWindow();
      void win.hide();
    } catch (err) {
      console.debug("Float bar direct hide error:", err);
    }
    void invoke("toggle_float_bar", { enabled: false }).catch(() => {});
  };

  const label = (key: string) => t(key, { lng: currentLang });
  const ranges = [
    ["all", "common.all", "floatBar.rangeAllHint"],
    ["today", "floatBar.today", "floatBar.rangeTodayHint"],
    ["session", "floatBar.session", "floatBar.rangeSessionHint"],
  ] as const;

  return (
    <div
      className="float-island"
      data-open={showBar}
      onMouseEnter={handleMouseEnter}
      onMouseLeave={handleMouseLeave}
      style={{ "--close-duration": CLOSE_DURATION + "ms" } as React.CSSProperties}
    >
      <div
        className="island-grip"
        data-tauri-drag-region
        onDoubleClick={handleOpenMain}
        title={label("floatBar.hoverHint")}
      />
      <div
        className="island-body"
        data-tauri-drag-region
        ref={capsuleRef}
        aria-hidden={!showBar}
        onDoubleClick={handleOpenMain}
        title={label("floatBar.capsuleHint")}
      >
        <div className="island-content" data-tauri-drag-region>
          <div className="island-viewport" data-tauri-drag-region>
            <div
              ref={metricsRef}
              className="island-metrics"
              data-tauri-drag-region
              style={{ maxWidth: rowLimit, translate: "0 -" + currentPage * ROW_HEIGHT + "px" }}
            >
              <div className="island-ranges" onDoubleClick={(e) => e.stopPropagation()}>
                {ranges.map(([id, name, hint]) => (
                  <button
                    key={id}
                    type="button"
                    tabIndex={showBar && currentPage === 0 ? 0 : -1}
                    aria-pressed={rangeMode === id}
                    onClick={(event) => handleSelectMode(id, event)}
                    title={id === "session" && rangeMode === id
                      ? t("floatBar.rangeSessionActiveHint", {
                          lng: currentLang, time: sessionStartTimeFormatted,
                        })
                      : label(hint)}
                  >
                    {label(name)}
                  </button>
                ))}
              </div>
              <Reading
                icon={<Coins color="#4ade80" />}
                value={money(totalCostNum, 2)}
                title={label("usage.cost")}
              />
              <Reading
                icon={<Cpu color="#64e1da" />}
                value={formatTokensCompact(totalTokensNum)}
                unit="tk"
                title={label("usage.tokens")}
              />
              <Reading
                icon={<Layers color="#b69eff" />}
                value={String(totalReqsNum)}
                unit={reqUnit}
                title={label("usage.totalRequests")}
              />
              {activeApps.map((app) => (
                <Reading
                  key={app.appType}
                  icon={
                    <AppGlyph
                      app={app.appType as AppId}
                      size={12}
                      badgeClassName="hidden"
                      className={["codex", "grokbuild", "opencode", "copilot"].includes(app.appType)
                        ? "island-monochrome" : undefined}
                    />
                  }
                  value={money(app.cost, 2)}
                  title={`${APP_DISPLAY_NAME[app.appType as AppId] ?? app.appType} · ${money(app.cost, 2)} · ${formatTokensCompact(app.tokens)} tokens · ${app.requests} ${reqUnit}`}
                />
              ))}
            </div>
          </div>
          {paged && pageCount > 1 && (
            <button
              className="island-next"
              type="button"
              tabIndex={showBar ? 0 : -1}
              onDoubleClick={(event) => event.stopPropagation()}
              onClick={() => setPage((currentPage + 1) % pageCount)}
              title={label("floatBar.nextPage")}
            >
              {currentPage + 1}/{pageCount} ›
            </button>
          )}
          <div className="island-tools" onDoubleClick={(e) => e.stopPropagation()}>
            <button
              type="button"
              tabIndex={showBar ? 0 : -1}
              onClick={handleSyncNow}
              disabled={isSyncing}
              title={label("floatBar.syncNow")}
            >
              <RefreshCw className={isSyncing ? "animate-spin" : undefined} />
            </button>
            <button
              type="button"
              tabIndex={showBar ? 0 : -1}
              onClick={togglePin}
              aria-pressed={pinned}
              title={label(pinned ? "floatBar.unpin" : "floatBar.pin")}
            >
              {pinned ? <Pin /> : <PinOff />}
            </button>
            <button
              type="button"
              tabIndex={showBar ? 0 : -1}
              onClick={handleOpenMain}
              title={label("floatBar.openFullDashboard")}
            >
              <SlidersHorizontal />
            </button>
            <button
              type="button"
              tabIndex={showBar ? 0 : -1}
              onClick={handleHideBar}
              title={label("floatBar.hide")}
            >
              <ChevronUp />
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
