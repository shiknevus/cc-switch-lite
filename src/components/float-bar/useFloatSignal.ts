import { useEffect, useState } from "react";
import { useSessionUsageLastSync } from "@/lib/query/usage";
import { useUsageEventBridge, type SyncCounts } from "@/hooks/useUsageEventBridge";

/** Ignore empty scans during the short green pulse, but clear a resolved error immediately. */
export function useFloatSignal() {
  // A newly created WebView can have missed the last scan event.
  const { data: lastScan } = useSessionUsageLastSync({ refetchInterval: false });
  const [pulse, setCounts] = useState<SyncCounts>();
  const counts = pulse ?? (lastScan && (lastScan.errors || lastScan.deferredFiles) ? lastScan : undefined);
  useUsageEventBridge((next) => {
    if (next.errors || next.deferredFiles || next.imported) setCounts(next);
    else setCounts((last) => last?.errors || last?.deferredFiles ? undefined : last);
  });

  useEffect(() => {
    if (!counts || counts.errors || counts.deferredFiles) return;
    const timer = window.setTimeout(() => setCounts(undefined), 10_000);
    return () => window.clearTimeout(timer);
  }, [counts]);

  const signal = !counts ? "idle" : !counts.errors && !counts.deferredFiles ? "new" :
    counts.imported ? "partial" : "error";
  const syncFailed = () => setCounts({ imported: 0, errors: 1, deferredFiles: 0, filesScanned: 0, lastCompletedAt: null });
  return { signal, counts, syncFailed };
}
