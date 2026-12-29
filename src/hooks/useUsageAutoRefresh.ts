import { useCallback, useEffect, useRef } from "react";
import { focusManager, useQueryClient } from "@tanstack/react-query";
import { usageApi } from "@/lib/api/usage";
import { usageKeys } from "@/lib/query/usage";
import type { SessionSyncResult } from "@/types/usage";

interface UsageAutoRefreshOptions {
  refreshIntervalMs: number;
  sessionAutoSyncEnabled: boolean;
  paused?: boolean;
  /** 时间范围随“现在”移动（今天、最近 24 小时等） */
  rollingRange?: boolean;
}

/** 随时间移动的范围多久重算一次：跨过午夜、滚动窗口移出旧记录都靠它 */
const ROLLING_RANGE_REFRESH_MS = 60_000;

/**
 * 后端按用户设置的间隔统一扫描，导入后由 useUsageEventBridge 刷新。
 * 打开、重新显示时补扫。没有新记录时只需每分钟重算一次滚动时间范围。
 */
export function useUsageAutoRefresh({
  refreshIntervalMs,
  sessionAutoSyncEnabled,
  paused = false,
  rollingRange = false,
}: UsageAutoRefreshOptions) {
  const queryClient = useQueryClient();
  const pendingSync = useRef<Promise<SessionSyncResult> | null>(null);

  // 手动同步复用尚未完成的静默扫描；慢扫描不会在后端互斥锁前排队累积。
  const syncSessionUsage = useCallback(() => {
    if (!pendingSync.current) {
      pendingSync.current = usageApi.syncSessionUsage().finally(() => {
        pendingSync.current = null;
      });
    }
    return pendingSync.current;
  }, []);

  useEffect(() => {
    if (paused) return;
    const catchUp = () => {
      if (sessionAutoSyncEnabled && refreshIntervalMs > 0 && focusManager.isFocused()) {
        void syncSessionUsage().catch((error) => console.debug("Session sync failed", error));
      }
    };
    catchUp();
    return focusManager.subscribe((focused) => {
      if (focused) {
        catchUp();
        void queryClient.invalidateQueries({ queryKey: usageKeys.all });
      }
    });
  }, [paused, queryClient, refreshIntervalMs, sessionAutoSyncEnabled, syncSessionUsage]);

  useEffect(() => {
    if (!rollingRange || paused) return;
    const timer = window.setInterval(() => {
      if (focusManager.isFocused()) {
        void queryClient.invalidateQueries({ queryKey: usageKeys.all });
      }
    }, ROLLING_RANGE_REFRESH_MS);
    return () => window.clearInterval(timer);
  }, [paused, queryClient, rollingRange]);

  return { syncSessionUsage };
}

