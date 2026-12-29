import { useEffect, useState } from "react";
import { useUsageEventBridge, type SyncCounts } from "@/hooks/useUsageEventBridge";

/** Ignore empty scans during the short green pulse, but clear a resolved error immediately. */
export function useFloatSignal() {
  const [counts, setCounts] = useState<SyncCounts>();
  useUsageEventBridge((next) => {
    if (next.errors || next.imported) setCounts(next);
    else setCounts((last) => last?.errors ? undefined : last);
  });

  useEffect(() => {
    if (!counts || counts.errors) return;
    const timer = window.setTimeout(() => setCounts(undefined), 10_000);
    return () => window.clearTimeout(timer);
  }, [counts]);

  const signal = !counts ? "idle" : !counts.errors ? "new" :
    counts.imported ? "partial" : "error";
  const syncFailed = () => setCounts({ imported: 0, errors: 1 });
  return { signal, counts, syncFailed };
}
