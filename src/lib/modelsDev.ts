import { queryOptions } from "@tanstack/react-query";
import { invoke } from "@tauri-apps/api/core";

// The native picker and startup sync share one catalog parser. Prices are decimal
// strings, with missing cache rates kept distinct from explicitly free cache.
export interface ModelsDevEntry {
  key: string;
  providerId: string;
  providerName: string;
  modelId: string;
  normalizedId: string;
  modelName: string;
  releaseDate: string;
  input: string;
  output: string;
  cacheRead: string | null;
  cacheWrite: string | null;
  common: boolean;
}

// Native entries arrive newest first, with the provider key as tie breaker.
// Keep this order for a preview that matches the native catalog selection.
export function pricingPreview(
  entries: readonly ModelsDevEntry[],
  selected: ReadonlySet<string>,
  explicit: ReadonlySet<string>,
  manualIds: readonly string[],
  deletedIds: readonly string[],
) {
  type Choice = ModelsDevEntry | "manual" | "deleted";
  const choices = new Map<string, Choice>();
  for (const id of manualIds) choices.set(id, "manual");
  for (const id of deletedIds) choices.set(id, "deleted");
  for (const prioritized of [true, false]) {
    for (const row of entries) {
      if (explicit.has(row.key) !== prioritized || !selected.has(row.key)) continue;
      if (!choices.has(row.normalizedId)) choices.set(row.normalizedId, row);
    }
  }
  return choices;
}

export const modelsDevQueryOptions = queryOptions({
  queryKey: ["models-dev"],
  queryFn: () => invoke<ModelsDevEntry[]>("get_models_dev_catalog"),
  staleTime: 60 * 60 * 1000,
  gcTime: 60 * 60 * 1000,
});

export const MODELS_DEV_SYNC_CONFIG_QUERY_KEY = ["models-dev-sync-config"] as const;
