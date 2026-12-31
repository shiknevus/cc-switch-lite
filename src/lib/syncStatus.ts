import type { SessionSyncResult, SyncCounts } from "@/types/usage";

export function syncOutcome(result: SessionSyncResult | SyncCounts) {
  const errors = Array.isArray(result.errors) ? result.errors.length : result.errors;
  const warning = errors > 0 || result.deferredFiles > 0;
  return {
    warning,
    key: warning ? "usage.sessionSync.incomplete" : "usage.sessionSync.syncCompleted",
    values: {
      imported: result.imported,
      errors,
      deferred: result.deferredFiles,
      files: result.filesScanned,
    },
  } as const;
}
