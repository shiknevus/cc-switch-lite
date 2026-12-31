import { useTranslation } from "react-i18next";
import type { Account } from "@/lib/api/accounts";
import { getLocaleFromLanguage } from "@/components/usage/format";
import { limitDetail, limitLabel, limitValue, quotaTime, quotaTone } from "@/lib/accountQuota";
import "./QuotaLines.css";

export function QuotaLines({ account }: { account: Account }) {
  const { t, i18n } = useTranslation();
  const locale = getLocaleFromLanguage(i18n.language);
  return (
    <div className="quota-lines">
      {account.quota?.limits.map((limit, index) => {
        const name = limitLabel(limit.name, t);
        const value = limit.unlimited ? t("accounts.unlimited") : limitValue(limit, locale);
        const count = limitDetail(limit, locale);
        const reset = limit.resetsAt ? t(limit.name === "resets" ? "accounts.expires" : "accounts.reset", {
          time: quotaTime(limit.resetsAt, locale),
        }) : "";
        const detail = [count, reset].filter(Boolean).join(" · ");
        const text = [name, t("accounts.remaining"), value, detail].filter(Boolean).join(" ");
        return (
          <div className="quota-line" data-tone={quotaTone(limit)} key={index} title={text} aria-label={text}>
            <div className="quota-line-heading">
              <span>{name}</span>
              <strong>{value}</strong>
            </div>
            {limit.remainingPercent != null && !limit.unlimited && (
              <div className="quota-track" role="meter" aria-label={name} aria-valuenow={limit.remainingPercent}
                aria-valuemin={0} aria-valuemax={100} aria-valuetext={text}>
                <div style={{ width: limit.remainingPercent + "%" }} />
              </div>
            )}
            {detail && <span className="quota-sub">{detail}</span>}
          </div>
        );
      })}
    </div>
  );
}
