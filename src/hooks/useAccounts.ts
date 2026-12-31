import { useCallback, useEffect, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useTauriEvent } from "./useTauriEvent";
import { accountsApi, type AccountStatus } from "@/lib/api/accounts";
import { needsRefresh, newerAccounts, selectedAccount } from "@/lib/accountQuota";

const key = ["accounts"] as const;

export function useAccounts(mode: "center" | "island", active: boolean, signingIn = false) {
  const client = useQueryClient();
  const query = useQuery({
    queryKey: key,
    queryFn: accountsApi.status,
    enabled: mode === "island" || active || signingIn,
    // A missed window event must not leave a pending device code inaccessible.
    refetchInterval: (query) => mode === "center" && (signingIn || query.state.data?.login) ? 1500 : false,
    retry: false,
    staleTime: 0,
    structuralSharing: (previous, next) => newerAccounts(previous as AccountStatus | undefined, next as AccountStatus),
  });
  const invalidate = useCallback(() => client.invalidateQueries({ queryKey: key }), [client]);
  useTauriEvent<number>("accounts-changed", (revision) => {
    const current = client.getQueryData<AccountStatus>(key);
    if (!current || current.revision < revision) void invalidate();
  });

  const status = query.data;
  const selected = selectedAccount(status);
  const working = useRef(new Set<string>());
  const [busy, setBusy] = useState(new Set<string>());
  const [error, setError] = useState<unknown>();
  const refresh = useCallback(async (accountId: string, force = true) => {
    if (working.current.has(accountId)) return;
    working.current.add(accountId);
    setBusy(new Set(working.current));
    setError(undefined);
    try {
      await accountsApi.refresh(accountId, force);
      if (force) await invalidate();
    } catch (err) {
      setError(err);
    } finally {
      working.current.delete(accountId);
      setBusy(new Set(working.current));
    }
  }, [invalidate]);

  // The backend checks the same policy and coalesces work across WebViews.
  // A hidden grip needs only the cached summary. A visible island queries
  // only its chosen account, independently of the session log scanner.
  useEffect(() => {
    if (!active || !status?.preferences.autoRefresh || !status.accounts.length ||
        (mode === "island" && !status.preferences.showInIsland)) return;
    const scan = () => {
      const now = Date.now();
      for (const account of status.accounts) {
        if (mode === "island" && account.id !== selected?.id) continue;
        if (needsRefresh(account, now)) void refresh(account.id, false);
      }
    };
    const start = window.setTimeout(scan, 75);
    const timer = window.setInterval(scan, 30_000);
    return () => {
      window.clearTimeout(start);
      window.clearInterval(timer);
    };
  }, [active, mode, refresh, selected?.id, status]);

  const select = async (accountId: string) => {
    try {
      setError(undefined);
      await accountsApi.select(accountId);
      await invalidate();
    } catch (err) {
      setError(err);
    }
  };

  return {
    status, selected, busy, refresh, select, invalidate,
    retry: () => { setError(undefined); return invalidate(); },
    error: query.error ?? error,
    loading: query.isPending,
  };
}

export type AccountsController = ReturnType<typeof useAccounts>;
