import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { Check, Gauge, Loader2, RefreshCw, Trash2, UsersRound } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Sheet, SheetBody, SheetContent, SheetDescription, SheetHeader, SheetTitle, SheetTrigger } from "@/components/ui/sheet";
import { Switch } from "@/components/ui/switch";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { AppGlyph } from "@/components/shell/AppGlyph";
import { getLocaleFromLanguage } from "@/components/usage/format";
import { accountsApi, type Account, type AccountPreferences, type LoginRequest } from "@/lib/api/accounts";
import { errorLabel, quotaAccounts, quotaTime, services } from "@/lib/accountQuota";
import { useAccounts, type AccountsController } from "@/hooks/useAccounts";
import { cn } from "@/lib/utils";
import { toast } from "@/lib/toast";
import { AccountLogin } from "./AccountLogin";
import { QuotaLines } from "./QuotaLines";

export function AccountCenter({ parked }: { parked: boolean }) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const [starting, setStarting] = useState(false);
  const controller = useAccounts("center", open && !parked, starting);
  const { status, busy, invalidate, refresh } = controller;
  const [removing, setRemoving] = useState<Account>();
  const [target, setTarget] = useState<Account>();
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const [connectedId, setConnectedId] = useState<string>();
  const top = useRef<HTMLDivElement>(null);

  useEffect(() => {
    let disposed = false;
    let unlisten: UnlistenFn | undefined;
    const check = async () => {
      if (await accountsApi.takeOpenRequest().catch(() => false)) setOpen(true);
    };
    // Register first, then consume a request made during cold startup.
    void listen("open-auth-center", () => void check()).then((off) => {
      if (disposed) return off();
      unlisten = off;
      void check();
    }).catch(() => { if (!disposed) void check(); });
    return () => { disposed = true; unlisten?.(); };
  }, []);

  const save = async (action: () => Promise<void>) => {
    setSaving(true);
    setError("");
    try {
      await action();
      await invalidate();
    } catch (e) {
      setError(errorLabel(e, t));
    } finally {
      setSaving(false);
    }
  };
  const start = async (request: LoginRequest) => {
    setError("");
    setStarting(true);
    try {
      const accountId = await accountsApi.start(request);
      if (accountId) setConnectedId(accountId);
      setTarget(undefined);
    } catch (e) {
      setError(errorLabel(e, t));
    } finally {
      await invalidate();
      setStarting(false);
    }
  };
  useEffect(() => {
    if (!open || !connectedId || starting) return;
    const account = status?.accounts.find((a) => a.id === connectedId);
    if (!account) return;
    document.getElementById("auth-account-" + account.id)?.scrollIntoView({ block: "nearest" });
    toast.success(t("accounts.connected", { service: services[account.provider].name }));
    setConnectedId(undefined);
  }, [connectedId, open, starting, status, t]);
  const selectTarget = (account?: Account) => {
    setTarget(account);
    setError("");
    top.current?.scrollIntoView({ block: "start" });
  };
  const loginId = status?.login?.id;
  useEffect(() => {
    // Also covers closing the sheet before the initial login event arrives.
    if (!open && loginId) void accountsApi.cancel(loginId).catch(() => undefined);
  }, [open, loginId]);
  const changeOpen = (next: boolean) => {
    setOpen(next);
    if (!next) {
      setTarget(undefined);
      setConnectedId(undefined);
      setError("");
    }
  };
  const changePreference = (key: keyof AccountPreferences, value: boolean) => {
    if (status) void save(() => accountsApi.save({ ...status.preferences, [key]: value }));
  };
  const queryable = quotaAccounts(status);

  return (
    <Sheet open={open} onOpenChange={changeOpen}>
      <SheetTrigger asChild>
        <Button variant="quiet" size="regular" className="shrink-0 px-2 text-fg-2" aria-label={t("accounts.title")}
          title={t("accounts.title")}>
          <UsersRound size={16} />
          <span className="hidden min-[1024px]:inline">{t("accounts.title")}</span>
        </Button>
      </SheetTrigger>
      <SheetContent width={560} closeLabel={t("common.close")}>
        <SheetHeader>
          <SheetTitle className="flex items-center gap-2"><UsersRound size={18} />{t("accounts.title")}</SheetTitle>
          <SheetDescription className="leading-5">{t("accounts.description")}</SheetDescription>
        </SheetHeader>
        <SheetBody className="space-y-4">
          <div ref={top} />
          {controller.loading && <Loader2 className="mx-auto animate-spin" size={18} />}
          {controller.error != null && (
            <div role="alert" className="flex items-center justify-between gap-2 rounded-control bg-danger-soft p-3 text-caption text-danger-text">
              {errorLabel(controller.error, t)}
              <Button size="compact" variant="neutral" onClick={() => void controller.retry()}>{t("common.retry")}</Button>
            </div>
          )}
          {status && (
            <>
              <div className="flex flex-wrap justify-between gap-x-3 gap-y-2">
                {(["openBrowser", "autoRefresh", "showInIsland"] as const).map((key) => (
                  <label key={key} className="flex cursor-pointer items-center gap-2 text-caption text-fg-2"
                    title={t("accounts." + key + "Hint")}>
                    <Switch size="sm" aria-label={t("accounts." + key)} disabled={saving}
                      checked={status.preferences[key]} onCheckedChange={(checked) => changePreference(key, checked)} />
                    {t("accounts." + key)}
                  </label>
                ))}
              </div>
              <AccountLogin key={target?.id ?? "new"} target={target} flow={status.login} starting={starting || saving}
                start={(request) => void start(request)} onReset={() => selectTarget()} />
              {error && <p role="alert" className="rounded-control bg-danger-soft p-3 text-caption text-danger-text">{error}</p>}
              <div className="flex items-center justify-between gap-2">
                <h3 className="flex items-center gap-2 text-body font-semibold">
                  <Gauge size={16} />{t("accounts.quota")}
                  <span className="text-caption text-fg-3">{status.accounts.length}</span>
                </h3>
                {queryable.length > 0 && (
                  <Button size="compact" variant="quiet" className="px-2" disabled={!!busy.size}
                    onClick={() => queryable.forEach((a) => void refresh(a.id))}>
                    <RefreshCw size={13} className={busy.size ? "animate-spin" : ""} />
                    {t("accounts.refreshAll")}
                  </Button>
                )}
              </div>
              {status.accounts.length === 0 ? (
                <div className="rounded-panel border border-dashed border-border-strong px-6 py-8 text-center">
                  <Gauge size={26} strokeWidth={1.5} className="mx-auto mb-3 text-fg-3" />
                  <p className="text-body font-medium">{t("accounts.empty")}</p>
                  <p className="mt-1 text-caption leading-5 text-fg-3">{t("accounts.emptyHint")}</p>
                </div>
              ) : (
                <div className="space-y-3">
                  {status.accounts.map((account) => (
                    <AccountCard key={account.id} account={account} controller={controller}
                      disabled={starting || saving || !!status.login} onReconnect={() => selectTarget(account)}
                      onRemove={() => setRemoving(account)} />
                  ))}
                </div>
              )}
            </>
          )}
        </SheetBody>
        <ConfirmDialog isOpen={!!removing} title={t("accounts.remove")} pending={saving}
          message={t("accounts.removeHint", { login: removing?.login ?? "" })} confirmText={t("accounts.remove")}
          onCancel={() => setRemoving(undefined)} onConfirm={() => {
            if (!removing) return;
            void save(async () => {
              await accountsApi.remove(removing.id);
              if (target?.id === removing.id) setTarget(undefined);
            });
            setRemoving(undefined);
          }} />
      </SheetContent>
    </Sheet>
  );
}

function AccountCard({ account, controller, disabled, onReconnect, onRemove }: {
  account: Account;
  controller: AccountsController;
  disabled: boolean;
  onReconnect: () => void;
  onRemove: () => void;
}) {
  const { t, i18n } = useTranslation();
  const { selected, status, refresh, select, busy } = controller;
  const active = selected?.id === account.id;
  const show = status?.preferences.showInIsland;
  const service = services[account.provider];
  const locale = getLocaleFromLanguage(i18n.language);
  const updating = busy.has(account.id);
  const refreshLabel = t(service.planOnly ? "accounts.refreshProfile" : "accounts.refresh");
  const meta = [service.name, account.plan,
    service.regions && t("accounts." + account.region),
    account.domain !== "github.com" && account.domain,
    account.linked && t("accounts.linked")].filter(Boolean).join(" · ");
  return (
    <article id={"auth-account-" + account.id} className={cn("scroll-my-3 space-y-3 rounded-panel border p-4", active && show ? "border-action/50" : "border-border")}>
      <div className="flex items-center gap-2">
        <span className="grid h-9 w-9 shrink-0 place-items-center rounded-control bg-subtle">
          <AppGlyph app={service.icon} size={20} badgeClassName="hidden" />
        </span>
        <div className="min-w-0 flex-1">
          <h4 className="truncate text-body font-semibold" title={account.login}>{account.login}</h4>
          <p className="truncate text-caption text-fg-3" title={meta}>{meta}</p>
        </div>
        {show && !service.planOnly && (
          <Button variant={active ? "quiet" : "neutral"} size="compact" className={cn("px-2", active && "text-success-text")}
            aria-pressed={active} onClick={() => { if (!active) void select(account.id); }}>
            {active && <Check size={13} />}{t(active ? "accounts.showing" : "accounts.pin")}
          </Button>
        )}
        <Button variant="quiet" size="icon-compact" onClick={() => void refresh(account.id)} disabled={updating}
          aria-label={refreshLabel} title={refreshLabel}>
          <RefreshCw size={14} className={updating ? "animate-spin" : ""} />
        </Button>
      </div>
      {account.quota && <QuotaLines account={account} />}
      {account.error && !(service.planOnly && account.error === "noQuota") ? (
        <p role="status" className="text-caption text-warning-text">
          {account.quota && t("accounts.stale") + " · "}{errorLabel(account.error, t)}
        </p>
      ) : !account.quota && (
        <p className="text-caption text-fg-3">
          {service.planOnly ? t("accounts.planOnly") : updating ? t("accounts.updating") : t("accounts.notQueried")}
        </p>
      )}
      <div className="flex items-center gap-1 border-t border-border pt-2 text-caption text-fg-3">
        <span className="min-w-0 flex-1 truncate">
          {account.quota ? t("accounts.updated", { time: quotaTime(account.quota.fetchedAt, locale) }) :
            t(account.linked ? "accounts.linked" : "accounts.authorized")}
        </span>
        <Button variant="quiet" size="compact" disabled={disabled} onClick={onReconnect} className="px-2 text-caption text-fg-2">
          {t(account.linked ? "accounts.relink" : "accounts.reconnect")}
        </Button>
        <Button variant="ghost" size="icon-compact" disabled={disabled} onClick={onRemove}
          aria-label={t("accounts.remove")} title={t("accounts.remove")} className="hover:text-danger-text"><Trash2 size={14} /></Button>
      </div>
    </article>
  );
}
