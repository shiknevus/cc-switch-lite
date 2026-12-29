import { focusManager, useQueryClient } from "@tanstack/react-query";
import { useTauriEvent } from "@/hooks/useTauriEvent";
import { usageKeys } from "@/lib/query/usage";

export type SyncCounts = { imported: number; errors: number };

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
    onSync?.(counts);
    void queryClient.invalidateQueries({
      queryKey: [...usageKeys.all, "session-last-sync"],
      refetchType: focusManager.isFocused() ? "active" : "none",
    });
  });
}
