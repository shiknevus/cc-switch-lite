import { useState } from "react";
import { useTranslation } from "react-i18next";
import { ChevronLeft, ChevronRight, CircleAlert, Gauge, RefreshCw, UsersRound } from "lucide-react";
import { QuotaLines } from "@/components/accounts/QuotaLines";
import { AppGlyph } from "@/components/shell/AppGlyph";
import { getLocaleFromLanguage } from "@/components/usage/format";
import type { AccountsController } from "@/hooks/useAccounts";
import { accountsApi, type Account } from "@/lib/api/accounts";
import {
  errorLabel, limitLabel, limitValue, maskedLogin, primaryLimit, quotaAccounts, quotaTime, quotaTone, services,
} from "@/lib/accountQuota";

export function QuotaReading({ account, mini, open, toggle }: {
  account?: Account;
  mini?: boolean;
  open?: boolean;
  toggle?: () => void;
}) {
  const { t, i18n } = useTranslation();
  const locale = getLocaleFromLanguage(i18n.language);
  const primary = primaryLimit(account);
  const primaryValue = limitValue(primary, locale, true);
  const stale = !!account?.error;
  const title = [
    t("accounts.quota"), account && services[account.provider].name,
    primary && t("accounts.remaining") + " · " + limitLabel(primary.name, t) + " " + primaryValue,
    stale && errorLabel(account.error, t),
  ].filter(Boolean).join("\n");
  if (mini) return account && primary ? (
    <span className="island-quota-mini" data-tone={quotaTone(primary)}>
      <Gauge size={12} />{stale && "≈"}{primaryValue}
    </span>
  ) : null;

  return (
    <button className="island-reading island-quota-reading" type="button"
      aria-label={title} title={title} aria-expanded={open} data-tone={quotaTone(primary)}
      onClick={toggle} onDoubleClick={(event) => event.stopPropagation()}>
      <Gauge />
      <span className="island-value">
        {account ? primary ? (
          <>
            {["five_hour", "seven_day", "thirty_day"].includes(primary.name) &&
              <small>{({ five_hour: "5h", seven_day: "7d", thirty_day: "30d" } as Record<string, string>)[primary.name]}</small>}
            {stale && "≈"}{primaryValue}
          </>
        ) : "—" : t("accounts.short")}
      </span>
      {stale && <CircleAlert className="island-quota-error" />}
    </button>
  );
}

export function AccountQuota({ controller }: { controller: AccountsController }) {
  const { t, i18n } = useTranslation();
  const locale = getLocaleFromLanguage(i18n.language);
  const { status, selected, busy, select, refresh, error, loading } = controller;
  const [openError, setOpenError] = useState(false);
  const accounts = quotaAccounts(status);
  const index = accounts.findIndex((a) => a.id === selected?.id);
  const choose = (step: number) => {
    const account = accounts[(index + step + accounts.length) % accounts.length];
    if (account) void select(account.id);
  };
  const manage = () => {
    setOpenError(false);
    void accountsApi.openCenter().catch(() => setOpenError(true));
  };
  const manageLabel = t("accounts.title");
  if (!selected) return (
    <div className="island-quota-empty">
      <span>{loading ? t("accounts.connecting") : error || openError ? errorLabel(error, t) :
        status?.accounts.length ? t("accounts.planOnly") : t("accounts.empty")}</span>
      <button type="button" onClick={manage}><UsersRound size={15} />{manageLabel}</button>
    </div>
  );

  const service = services[selected.provider];
  const updating = busy.has(selected.id);
  const problem = error || (openError ? "unavailable" : selected.error);
  const info = problem ? errorLabel(problem, t) : updating ? t("accounts.updating") : t("accounts.notQueried");
  const updated = selected.quota ? t("accounts.updated", { time: quotaTime(selected.quota.fetchedAt, locale) }) : "";
  return (
    <div className="island-quota" onWheel={(e) => e.stopPropagation()}>
      <div className="island-quota-head">
        {accounts.length > 1 && (
          <>
            <button type="button" onClick={() => choose(-1)} aria-label={t("accounts.previous")} title={t("accounts.previous")}>
              <ChevronLeft />
            </button>
            <small>{index + 1}/{accounts.length}</small>
            <button type="button" onClick={() => choose(1)} aria-label={t("accounts.next")} title={t("accounts.next")}>
              <ChevronRight />
            </button>
          </>
        )}
        <AppGlyph app={service.icon} size={14} badgeClassName="hidden" />
        <strong title={[service.name, selected.plan, maskedLogin(selected.login)].filter(Boolean).join(" · ")}>
          <span>{service.name} · </span>{maskedLogin(selected.login)}{selected.plan && " · " + selected.plan}
        </strong>
        <span className="island-quota-remaining">{t("accounts.remaining")}</span>
        <button type="button" disabled={updating} aria-label={t("accounts.refresh")} title={t("accounts.refresh")}
          onClick={() => void refresh(selected.id)}>
          <RefreshCw className={updating ? "animate-spin" : ""} />
        </button>
        <button type="button" onClick={manage} title={manageLabel} aria-label={manageLabel}><UsersRound /></button>
      </div>
      {selected.quota ? (
        <>
          <div className="island-quota-scroll" key={selected.id} tabIndex={0} aria-label={t("accounts.quota")}>
            <QuotaLines account={selected} />
          </div>
          <div className="island-quota-time" role="status" data-error={!!problem} title={problem ? info + " · " + updated : updated}>
            {problem && t("accounts.stale") + " · " + info + " · "}{updated}
          </div>
        </>
      ) : (
        <div className="island-quota-notice" role="status" title={info}>{info}</div>
      )}
    </div>
  );
}
