import { focusManager, useQueryClient } from "@tanstack/react-query";
import { useTauriEvent } from "@/hooks/useTauriEvent";
import { usageKeys } from "@/lib/query/usage";

import type { SyncCounts } from "@/types/usage";
export type { SyncCounts } from "@/types/usage";

/** Invalidate usage queries when the backend imports new rows or completes a scan. */
export function useUsageEventBridge(onSync?: (counts: SyncCounts) => void) {
  const queryClient = useQueryClient();

  useTauriEvent("usage-log-recorded", () => {
    void queryClient.invalidateQueries({
      queryKey: usageKeys.all,
      refetchType: focusManager.isFocused() ? "active" : "none",
    });
  });

  useTauriEvent<SyncCounts>("usage-sync-finished", (counts) => {
    // Imports also emit usage-log-recorded. Empty/failed scans still change
    // diagnostics, so refresh just an open storage panel in that case.
    if (counts.imported === 0) {
      void queryClient.invalidateQueries({
        queryKey: usageKeys.storage(),
        refetchType: focusManager.isFocused() ? "active" : "none",
      });
    }
    onSync?.(counts);
    queryClient.setQueryData([...usageKeys.all, "session-last-sync"], counts);
  });
}
