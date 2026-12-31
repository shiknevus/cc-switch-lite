import React, { useState, useEffect, useLayoutEffect, useRef, useMemo } from "react";
import { useTranslation } from "react-i18next";
import { syncOutcome } from "@/lib/syncStatus";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  ChevronDown,
  Check,
  CircleAlert,
  Coins,
  Copy,
  Cpu,
  Ellipsis,
  EyeOff,
  History,
  Minimize2,
  SlidersHorizontal,
  Pin,
  PinOff,
  RefreshCw,
  ChevronUp,
} from "lucide-react";
import { useSettings } from "@/hooks/useSettings";
import { useMoneyFormat } from "@/hooks/useMoneyFormat";
import { useRememberedChoice } from "@/components/usage/rememberedChoice";
import { useRecentRequests, useUsageSummaryByApp } from "@/lib/query/usage";
import { fmtInt, formatHitRatePercent, formatTokensCompact, getLocaleFromLanguage } from "@/components/usage/format";
import { pickSummary, summaryCostText } from "@/components/usage/usageSummary";
import { AppGlyph } from "@/components/shell/AppGlyph";
import type { AppId } from "@/types";
import { appName, RecentReadings, UsageReadings, useRequestReading } from "./Readings";
import { Trend } from "./Trend";
import { FLOAT_RANGES, useFloatRange } from "./useFloatRange";
import { useFloatSignal } from "./useFloatSignal";
import { useAccounts } from "@/hooks/useAccounts";
import { AccountQuota, QuotaReading } from "./AccountQuota";
import { usageApi } from "@/lib/api/usage";
import "./FloatBar.css";

const OPEN_DELAY = 60;
const CLOSE_DELAY = 320;
const SHRINK_GRACE = 1_500;
const CLOSE_DURATION = 175;
const WINDOW_MARGIN = 7;
const ROW_HEIGHT = 28;
const PANEL_TOP = 45;
type PanelKind = "cost" | "tokens" | "summary" | "recent" | "quota";
type Panel = { kind: PanelKind; appType?: string };

function ActionButton({
  icon, title, errorTitle, disabled, action, tabIndex, caption,
}: {
  icon: React.ReactNode;
  caption?: string;
  title: string;
  errorTitle: string;
  disabled?: boolean;
  action: () => Promise<{ message: string; warning?: boolean }>;
  tabIndex: number;
}) {
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ message: string; warning?: boolean }>();
  useEffect(() => {
    if (!result) return;
    const timer = window.setTimeout(() => setResult(undefined), 3000);
    return () => window.clearTimeout(timer);
  }, [result]);

  const run = async () => {
    setResult(undefined);
    setBusy(true);
    try {
      setResult(await action());
    } catch {
      setResult({ message: errorTitle, warning: true });
    } finally {
      setBusy(false);
    }
  };

  return (
    <button
      type="button"
      role={caption ? "menuitem" : undefined}
      tabIndex={tabIndex}
      title={result?.message ?? title}
      aria-label={title}
      aria-busy={busy}
      onClick={run}
      disabled={disabled || busy}
    >
      {busy ? <RefreshCw className="animate-spin" /> : !result ? icon :
        result.warning ? <CircleAlert color="#fbbf24" /> : <Check color="#4ade80" />}
      {caption && <span>{caption}</span>}
      <span className="sr-only" role="status">{result?.message}</span>
    </button>
  );
}

export function FloatBar() {
  const { t, i18n } = useTranslation();
  const { settings, autoSaveSettings } = useSettings();
  const { money, moneyTitle, currency } = useMoneyFormat();
  const { signal, counts, syncFailed } = useFloatSignal();
  const { selected, range: activeRange, start, select, onWheel } = useFloatRange();
  const rangeMode = selected.id;
  const [idle, setIdle] = useRememberedChoice("cc_float_idle", ["mini", "grip"] as const, "grip");
  const mini = idle === "mini";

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
  const [panel, setPanel] = useState<Panel | null>(null);
  const [moreOpen, setMoreOpen] = useState(false);
  const moreButton = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const hoverTimer = useRef<number | undefined>(undefined);
  const showBar = expanded || pinned || !autoHide;
  const enabled = settings?.floatBarEnabled === true;
  const active = enabled && (showBar || mini);
  const accounts = useAccounts("island", active);
  const showQuota = accounts.status?.preferences.showInIsland ?? true;
  const quotaOpen = panel?.kind === "quota";
  useEffect(() => {
    if (!showQuota && quotaOpen) setPanel(null);
  }, [showQuota, quotaOpen]);
  const panelOpen = enabled && showBar && !!panel;
  const recentOpen = panel?.kind === "recent";
  const [olderId, setOlderId] = useState<string>();
  const appType = panel?.appType;
  const menuVisible = enabled && showBar && moreOpen;
  const closeView = React.useCallback(() => {
    if (moreOpen) {
      setMoreOpen(false);
      moreButton.current?.focus({ preventScroll: true });
    } else {
      setPanel(null);
    }
  }, [moreOpen]);

  // A temporarily disabled action (e.g. Copy) can return focus to the WebView.
  useEffect(() => {
    if (!panelOpen && !menuVisible) return;
    const dismiss = (event: KeyboardEvent) => {
      if (event.key === "Escape") closeView();
    };
    window.addEventListener("keydown", dismiss);
    return () => window.removeEventListener("keydown", dismiss);
  }, [panelOpen, menuVisible, closeView]);
  const toggleView = (kind: PanelKind, scope = appType) => {
    setMoreOpen(false);
    setPanel(!moreOpen && panel?.kind === kind && scope === appType ? null : { kind, appType: scope });
  };
  useEffect(() => {
    if (!showBar || !enabled) {
      setPanel(null);
      setMoreOpen(false);
    }
  }, [showBar, enabled]);

  useLayoutEffect(() => {
    if (menuVisible) menuRef.current?.querySelector<HTMLButtonElement>("button:enabled")?.focus({ preventScroll: true });
  }, [menuVisible]);

  const onMenuKey = (event: React.KeyboardEvent<HTMLDivElement>) => {
    const keys = ["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Home", "End"];
    if (!keys.includes(event.key)) return;
    event.preventDefault();
    const items = Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>("button:enabled"));
    const current = items.findIndex((button) => button === document.activeElement);
    const step = event.key === "ArrowLeft" || event.key === "ArrowUp" ? -1 : 1;
    const next = event.key === "Home" ? 0 : event.key === "End" ? items.length - 1 :
      (current + step + items.length) % items.length;
    items[next]?.focus({ preventScroll: true });
  };

  const recent = useRecentRequests(
    activeRange, appType, recentOpen && panelOpen,
  );
  const logs = recent.data ?? [];
  // Follow new imports at the head. When browsing back, keep the same request selected.
  const index = olderId ? Math.max(0, logs.findIndex((log) => log.requestId === olderId)) : 0;
  const request = useRequestReading(recentOpen && !recent.isError ? logs[index] : undefined);
  useLayoutEffect(() => setOlderId(undefined), [activeRange, recentOpen, appType]);

  const { data: appSummaries, isPlaceholderData, isPending, isError } =
    useUsageSummaryByApp(activeRange, undefined, { enabled: active, refetchInterval: active ? 30_000 : false });
  const summary = useMemo(
    () => pickSummary(appSummaries ?? [], appType),
    [appSummaries, appType],
  );
  const locale = getLocaleFromLanguage(currentLang);
  // 切换时间范围时查询会短暂保留旧数据，不能按新范围展示或复制。
  const placeholder = isPending || isPlaceholderData ? "…" : isError ? "—" : undefined;

  // 计算当前范围内的数值
  const totalCostNum = summary ? parseFloat(summary.totalCost) || 0 : 0;
  const formattedCost = (digits: number) => summaryCostText(summary, money(totalCostNum, digits), "—");
  const costNotes = summary ? t("usage.summaryCostNotes", { ...summary }) : "";
  const totalTokensNum = summary?.realTotalTokens ?? 0;
  const totalReqsNum = summary?.totalRequests ?? 0;
  const input = summary?.totalInputTokens ?? 0;
  const output = summary?.totalOutputTokens ?? 0;
  const read = summary?.totalCacheReadTokens ?? 0;
  const write = summary?.totalCacheCreationTokens ?? 0;
  const hitRate = summary && input + read + write > 0
    ? formatHitRatePercent(summary.cacheHitRate) : "—";
  const successRate = summary && totalReqsNum > 0
    ? formatHitRatePercent(summary.successRate / 100) : "—";

  // 严格从左到右按花费金额降序排列（花费最高排在最左侧）
  const activeApps = useMemo(() => {
    if (!appSummaries) return [];
    return appSummaries
      .map((item) => ({
        appType: item.appType,
        cost: parseFloat(item.summary.totalCost) || 0,
        summary: item.summary,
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
  const toolsRef = useRef<HTMLDivElement>(null);
  const miniRef = useRef<HTMLDivElement>(null);
  const [miniWidth, setMiniWidth] = useState(0);
  const [toolsWidth, setToolsWidth] = useState(0);
  const [barWidth, setBarWidth] = useState(0);
  const shrinkGraceUntil = useRef(0);
  const [availableWidth, setAvailableWidth] = useState(() => window.screen.availWidth);

  useLayoutEffect(() => {
    const row = capsuleRef.current;
    const tools = toolsRef.current;
    const idleBar = miniRef.current;
    if (!row || !tools || !idleBar) return;
    let previousWidth = 0;
    const measure = () => {
      const width = Math.ceil(row.getBoundingClientRect().width);
      // A shorter result can move the edge past a stationary pointer.
      if (width < previousWidth) shrinkGraceUntil.current = performance.now() + SHRINK_GRACE;
      previousWidth = width;
      setBarWidth(width);
      setToolsWidth(Math.ceil(tools.getBoundingClientRect().width));
      setMiniWidth(Math.ceil(idleBar.getBoundingClientRect().width));
    };
    const updateScreen = () => setAvailableWidth(window.screen.availWidth);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(row);
    observer.observe(tools);
    observer.observe(idleBar);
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
  const compact = availableWidth < 520;
  const pageControlWidth = compact ? 42 : 55;
  const maxWidth = availableWidth - (compact ? 0 : 24) - 2 * WINDOW_MARGIN;
  const bodyPadding = compact ? 6 : 12;
  const metricsLimit = maxWidth - 2 * bodyPadding - toolsWidth;
  const paged = metricsWidth > metricsLimit;
  const rowLimit = Math.max(1, metricsLimit - (paged ? pageControlWidth : 0));
  const currentPage = Math.min(page, pageCount - 1);

  useLayoutEffect(() => {
    const metrics = metricsRef.current;
    if (!metrics) return;
    const measure = () => {
      const widths = Array.from(metrics.children, (el) => el.getBoundingClientRect().width);
      setMetricsWidth(Math.ceil(widths.reduce((sum, w) => sum + w, 0)));
      setPageCount(Math.max(1, Math.round(metrics.offsetHeight / ROW_HEIGHT)));
      // Only visible buttons should receive keyboard focus.
      for (const cell of metrics.children) {
        if (cell instanceof HTMLElement) {
          cell.inert = !showBar || cell.offsetTop !== currentPage * ROW_HEIGHT;
        }
      }
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(metrics);
    for (const cell of metrics.children) observer.observe(cell);
    return () => observer.disconnect();
  }, [activeApps, rowLimit, showBar, currentPage, appType, showQuota]);

  useLayoutEffect(() => setPage(0), [activeRange, pageCount]);
  // An amount can be wider than a percentage. Keep the highlighted quota
  // reading in view when switching accounts causes the metrics to wrap.
  useLayoutEffect(() => {
    if (!quotaOpen) return;
    const reading = metricsRef.current?.querySelector<HTMLElement>(".island-quota-reading");
    if (reading) setPage(Math.round(reading.offsetTop / ROW_HEIGHT));
  }, [accounts.selected?.id, activeRange, metricsWidth, pageCount, quotaOpen, rowLimit]);

  const trend = panel?.kind === "cost" || panel?.kind === "tokens";
  const limitCount = accounts.selected?.quota?.limits.length ?? 0;
  // Match the 174px quota grid and keep the entire native window under 240px.
  const quotaPadding = Math.min(28, Math.max(16, barWidth * 0.03));
  const columns = Math.max(1, Math.floor((barWidth - 2 * quotaPadding + 12) / 194));
  const quotaHeight = !accounts.selected ? 80 : limitCount === 0 ? 106
    : barWidth < 440 ? Math.min(186, 65 + 31 * limitCount)
    : limitCount > columns ? 186 : 132;
  const panelHeight = quotaOpen ? quotaHeight : barWidth < (trend ? 460 : 600) ? 132 : 94;
  const narrowMenu = barWidth < (isEn || isJa ? 580 : 470);
  const menuHeight = narrowMenu ? 82 : 46;
  const customHeight = menuVisible || panelOpen ?
    PANEL_TOP + (menuVisible ? menuHeight : panelHeight) + WINDOW_MARGIN : undefined;
  const hasOpened = useRef(false);
  const settingsLoaded = settings !== null;
  const customWidth = showBar ? barWidth + 2 * WINDOW_MARGIN : mini ? miniWidth : undefined;

  useEffect(() => {
    if (!settingsLoaded || customWidth === 0) return;
    const resize = () => {
      void invoke("set_float_bar_expanded", {
        expanded: showBar,
        pinned,
        customWidth,
        customHeight,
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
  }, [customWidth, customHeight, showBar, pinned, settingsLoaded, visibilityRevision]);

  // The tray can reopen an existing window at the native default width.
  useEffect(() => {
    const status = listen<boolean>("float-bar-status-changed", ({ payload }) => {
      window.clearTimeout(hoverTimer.current);
      if (payload) refreshWindow();
      else {
        setExpanded(false);
        setPanel(null);
      }

    });
    return () => {
      void status.then((unlisten) => unlisten());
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

  // Escape can remove the hovered child and shrink the window in the same
  // frame. The root still gets mouseleave, but React's delegated mouseout
  // no longer has a mounted child to dispatch from.
  const islandRef = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const island = islandRef.current;
    if (!island) return;
    const leave = (event: MouseEvent) => {
      window.clearTimeout(hoverTimer.current);
      if ((!pinned && autoHide) || moreOpen) {
        // Give the user time to read the new totals if the bar shrank away
        // horizontally. Moving down to another window still hides it promptly.
        const delay = event.clientY >= 0 && event.clientY < island.clientHeight
          ? Math.max(CLOSE_DELAY, shrinkGraceUntil.current - performance.now())
          : CLOSE_DELAY;
        hoverTimer.current = window.setTimeout(() => {
          setMoreOpen(false);
          if (!pinned && autoHide) setExpanded(false);
        }, delay);
      }
    };
    island.addEventListener("mouseleave", leave);
    return () => island.removeEventListener("mouseleave", leave);
  }, [pinned, autoHide, moreOpen]);

  const togglePin = () => {
    setPinned(!pinned);
    void autoSaveSettings({ floatBarPinned: !pinned }).then((saved) => {
      if (!saved) setPinned(pinned);
    });
  };

  // 打开主控制面板
  const handleOpenMain = (e: React.MouseEvent) => {
    e.stopPropagation();
    setMoreOpen(false);
    void invoke("open_main_window_from_float");
  };

  const hideBar = async () => {
    // The native command hides the window after the preference commits.
    await invoke("toggle_float_bar", { enabled: false });
    return { message: t("floatBar.hideBar") };
  };

  const label = (key: string) => t(key, { lng: currentLang });
  const sessionStart = start ? new Date(start * 1000).toLocaleString(locale) : "";
  const syncStatus = counts ? t("floatBar.syncStatus", { ...counts }) : "";
  const hint = [label("floatBar.capsuleHint"), label("floatBar.wheel")].join(" · ");
  const rangeLabel = label(selected.name);
  const exact = (key: string, count: number) =>
    `${label(key)} ${fmtInt(count, locale)}`;
  const tokenBreakdown = [
    exact("usage.freshInput", input),
    exact("usage.outputTokens", output),
    exact("usage.cacheReadTokens", read),
    exact("usage.logColumns.cacheWrite", write),
  ].join(" · ");
  const rates = `${label("usage.cacheHitRate")} ${hitRate} · ${label("usage.successRate")} ${successRate}`;
  const copySummary = async () => {
    if (recentOpen) {
      if (!request) throw new Error("No current request");
      await navigator.clipboard.writeText(request.text);
      return { message: label("floatBar.requestCopied") };
    }
    const start = rangeMode === "session" ? " " + sessionStart + " →" : "";
    const text = [
      `${appType ? appName(appType) : label("floatBar.allApps")} · ${rangeLabel}${start} ${new Date().toLocaleString(locale)}`,
      `${label("usage.cost")} ${summaryCostText(summary, money(totalCostNum, 6) + " " + currency, label("usage.unpriced"))} · ${exact("usage.tokens", totalTokensNum)} · ${exact("usage.totalRequests", totalReqsNum)}`,
      costNotes,
      tokenBreakdown,
      rates,
    ].join("\n");
    await navigator.clipboard.writeText(text);
    return { message: label("floatBar.copied") };
  };
  const syncNow = async () => {
    const result = await usageApi.syncSessionUsage().catch((error) => {
      syncFailed();
      throw error;
    });
    const outcome = syncOutcome(result);
    return {
      message: t(outcome.key, outcome.values),
      warning: outcome.warning,
    };
  };

  return (
    <div
      ref={islandRef}
      className="float-island"
      data-open={showBar}
      data-compact={compact}
      data-mini={mini}
      data-signal={signal}
      onWheel={showBar || mini ? onWheel : undefined}
      onMouseEnter={handleMouseEnter}
      style={{ "--close-duration": CLOSE_DURATION + "ms" } as React.CSSProperties}
    >
      <div
        className="island-grip"
        data-tauri-drag-region
        onDoubleClick={handleOpenMain}
        title={syncStatus || label("floatBar.hoverHint")}
      />
      <div
        ref={miniRef}
        className="island-mini"
        data-tauri-drag-region
        aria-hidden={showBar || !mini}
        onDoubleClick={handleOpenMain}
        title={[appType && appName(appType), rangeLabel, syncStatus, hint].filter(Boolean).join(" · ")}
      >
        <span className="island-dot" />
        {appType && <AppGlyph app={appType as AppId} size={12} badgeClassName="hidden" />}
        <span className="island-mini-label">{rangeLabel}</span>
        <span className="island-mini-cost">{placeholder ?? formattedCost(2)}</span>
        <Cpu size={12} color="#64e1da" />
        <span>{placeholder ?? formatTokensCompact(totalTokensNum, locale)}</span>
        {showQuota && <QuotaReading account={accounts.selected} mini />}
      </div>
      <div
        className="island-body"
        style={{ paddingInline: bodyPadding, minWidth: isPlaceholderData ? Math.min(barWidth, maxWidth) : undefined }}
        data-tauri-drag-region
        ref={capsuleRef}
        aria-hidden={!showBar}
        onDoubleClick={handleOpenMain}
        title={hint}
        onClickCapture={(event) => {
          if (moreOpen && !(event.target as Element).closest(".island-more")) {
            setMoreOpen(false);
          }
        }}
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
                {FLOAT_RANGES.map(({ id, name, hint }) => (
                  <button
                    key={id}
                    type="button"
                    aria-pressed={rangeMode === id}
                    onClick={() => select(id, "click")}
                    title={id === "session" && sessionStart
                      ? t("floatBar.rangeSessionActiveHint", { time: sessionStart })
                      : label(hint)}
                  >
                    {label(name)}
                  </button>
                ))}
              </div>
              <button
                type="button"
                className="island-reading island-cost"
                aria-expanded={panel?.kind === "cost"}
                aria-label={label("floatBar.costTrend")}
                onClick={() => toggleView("cost")}
                onDoubleClick={(event) => event.stopPropagation()}
                title={[label("floatBar.costTrend"), !placeholder && summaryCostText(summary, moneyTitle(totalCostNum, 6), label("usage.unpriced")), !placeholder && costNotes].filter(Boolean).join(" · ")}
              >
                <Coins color="#4ade80" />
                <span className="island-value">{placeholder ?? formattedCost(2)}</span>
              </button>
              <button
                type="button"
                className="island-reading island-tokens"
                aria-expanded={panel?.kind === "tokens"}
                aria-label={label("floatBar.tokenTrend")}
                onClick={() => toggleView("tokens")}
                onDoubleClick={(event) => event.stopPropagation()}
                title={placeholder ? label("floatBar.tokenTrend") : `${exact("usage.tokens", totalTokensNum)}\n${tokenBreakdown}`}
              >
                <Cpu color="#64e1da" />
                <span className="island-value">
                  {placeholder ?? formatTokensCompact(totalTokensNum, locale)}<small>tk</small>
                </span>
              </button>
              <button
                className="island-reading island-requests"
                type="button"
                aria-expanded={recentOpen}
                onClick={() => toggleView("recent")}
                onDoubleClick={(event) => event.stopPropagation()}
                aria-label={label("floatBar.recent")}
                title={[label("floatBar.recent"), !placeholder && rates].filter(Boolean).join("\n")}
              >
                <History color="#b69eff" />
                <span className="island-value">
                  {placeholder ?? fmtInt(totalReqsNum, locale)}<small>{reqUnit}</small>
                </span>
              </button>
              {showQuota && (
                <QuotaReading account={accounts.selected} open={quotaOpen} toggle={() => toggleView("quota")} />
              )}
              {activeApps.map((app) => (
                <button
                  key={app.appType}
                  className="island-reading island-app"
                  type="button"
                  disabled={!!placeholder}
                  aria-pressed={appType === app.appType}
                  onDoubleClick={(event) => event.stopPropagation()}
                  onClick={() => toggleView("summary", app.appType)}
                  aria-label={t("floatBar.appDetails", { app: appName(app.appType) })}
                  title={placeholder ?? `${t("floatBar.appDetails", { app: appName(app.appType) })}\n${summaryCostText(app.summary, money(app.cost, 2), "—")} · ${formatTokensCompact(app.tokens, locale)} tokens · ${app.requests} ${reqUnit}`}
                >
                  <AppGlyph app={app.appType as AppId} size={12} badgeClassName="hidden" />
                  <span className="island-value">{placeholder ?? summaryCostText(app.summary, money(app.cost, 2), "—")}</span>
                </button>
              ))}
            </div>
          </div>
          {paged && pageCount > 1 && (
            <button
              className="island-next"
              style={{ width: pageControlWidth - 4 }}
              type="button"
              tabIndex={showBar ? 0 : -1}
              onDoubleClick={(event) => event.stopPropagation()}
              onClick={() => setPage((currentPage + 1) % pageCount)}
              title={label("floatBar.nextPage")}
            >
              {currentPage + 1}/{pageCount} ›
            </button>
          )}
          <div className="island-tools" ref={toolsRef} onDoubleClick={(e) => e.stopPropagation()}>
            <ActionButton
              icon={<RefreshCw className="island-sync-icon" />}
              tabIndex={showBar ? 0 : -1}
              title={[label("floatBar.syncNow"), syncStatus].filter(Boolean).join("\n")}
              errorTitle={label("floatBar.syncFailed")}
              action={syncNow}
            />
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
              ref={moreButton}
              type="button"
              className="island-more"
              tabIndex={showBar ? 0 : -1}
              aria-haspopup="menu"
              aria-controls={menuVisible ? "island-more-menu" : undefined}
              aria-expanded={menuVisible}
              aria-label={label("floatBar.more")}
              title={label("floatBar.more")}
              onClick={() => setMoreOpen(!moreOpen)}
              onKeyDown={(e) => {
                if (e.key === "ArrowDown") {
                  e.preventDefault();
                  setMoreOpen(true);
                }
              }}
            >
              <Ellipsis />
            </button>
            <button
              className="island-detail-toggle"
              type="button"
              tabIndex={showBar ? 0 : -1}
              aria-expanded={panelOpen && !menuVisible}
              onClick={() => {
                if (menuVisible && panelOpen) setMoreOpen(false);
                else if (panelOpen) closeView();
                else toggleView("summary");
              }}
              title={label(panelOpen && !menuVisible ? "floatBar.collapse" : "floatBar.details")}
            >
              {panelOpen && !menuVisible ? <ChevronUp /> : <ChevronDown />}
            </button>
          </div>
        </div>
      </div>
      {menuVisible ? (
        <div
          ref={menuRef}
          id="island-more-menu"
          className="island-menu"
          data-narrow={narrowMenu}
          role="menu"
          aria-label={label("floatBar.more")}
          style={{ top: PANEL_TOP, width: barWidth, height: menuHeight }}
          onKeyDown={onMenuKey}
        >
          <ActionButton
            icon={<Copy />}
            tabIndex={0}
            caption={label(recentOpen ? "floatBar.copyOne" : "floatBar.copyUsage")}
            title={label(recentOpen ? "floatBar.copyRequest" : "floatBar.copy")}
            errorTitle={label("prompts.copyFailed")}
            disabled={recentOpen ? !request : !!placeholder || !summary}
            action={copySummary}
          />
          <button
            type="button"
            role="menuitemcheckbox"
            className="island-mini-toggle"
            disabled={pinned || !autoHide}
            onClick={() => setIdle(mini ? "grip" : "mini")}
            aria-checked={mini}
            title={label(pinned || !autoHide ? "floatBar.miniDisabled" : mini ? "floatBar.grip" : "floatBar.mini")}
          >
            <Minimize2 />
            <span>{label(mini ? "floatBar.useGrip" : "floatBar.useMini")}</span>
          </button>
          <button
            type="button"
            role="menuitem"
            onClick={handleOpenMain}
            title={label("floatBar.openFullDashboard")}
          >
            <SlidersHorizontal />
            <span>{label("floatBar.dashboard")}</span>
          </button>
          <ActionButton
            icon={<EyeOff />}
            tabIndex={0}
            title={label("floatBar.hide")}
            caption={label("floatBar.hideBar")}
            errorTitle={label("floatBar.hideFailed")}
            action={hideBar}
          />
        </div>
      ) : panelOpen && panel && (
        <section
          className="island-panel"
          data-view={panel.kind}
          style={{ top: PANEL_TOP, width: barWidth, height: panelHeight }}
          aria-label={quotaOpen ? label("accounts.quota") : appType ? appName(appType) : label("floatBar.allApps")}
        >
          {panel.kind === "quota" ? (
            <AccountQuota controller={accounts} />
          ) : panel.kind === "recent" ? (
            <RecentReadings
              request={request}
              pending={recent.isPending}
              error={recent.isError}
              index={index}
              count={logs.length}
              onSelect={(i) => setOlderId(i === 0 ? undefined : logs[i]?.requestId)}
            />
          ) : panel.kind === "summary" ? (
            <UsageReadings
              appType={appType}
              cost={placeholder ?? formattedCost(4)}
              tokens={placeholder ?? formatTokensCompact(totalTokensNum, locale)}
              requests={placeholder ?? fmtInt(totalReqsNum, locale) + " " + reqUnit}
              input={placeholder ?? formatTokensCompact(input, locale)}
              output={placeholder ?? formatTokensCompact(output, locale)}
              hitRate={placeholder ?? hitRate}
              successRate={placeholder ?? successRate}
              breakdown={placeholder ?? tokenBreakdown}
            />
          ) : (
            <Trend range={activeRange} metric={panel.kind} appType={appType} />
          )}
        </section>
      )}
    </div>
  );
}
