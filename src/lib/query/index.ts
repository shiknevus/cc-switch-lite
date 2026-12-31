import { QueryClient, useQuery, useMutation } from "@tanstack/react-query";
import { settingsApi } from "@/lib/api/settings";
import type { Settings } from "@/types";

export const queryClient = new QueryClient({
  defaultOptions: {
    queries: {
      staleTime: 1000 * 30,
      retry: 1,
    },
  },
});

export const settingsKeys = {
  all: ["settings"] as const,
};

// An IPC reply can arrive after another window has already committed a change.
export function newerSettings(previous: Settings | undefined, next: Settings) {
  return (previous?.revision ?? -1) > (next.revision ?? 0) ? previous! : next;
}

export function acceptSettings(next: Settings) {
  queryClient.setQueryData<Settings>(settingsKeys.all, (current) => newerSettings(current, next));
}

export function useSettingsQuery() {
  return useQuery({
    queryKey: settingsKeys.all,
    queryFn: () => settingsApi.get(),
    structuralSharing: (previous, next) =>
      newerSettings(previous as Settings | undefined, next as Settings),
  });
}

export function useUpdateSettingsMutation() {
  return useMutation({
    mutationFn: (settings: Partial<Settings>) => settingsApi.save(settings),
    onSuccess: acceptSettings,
  });
}

