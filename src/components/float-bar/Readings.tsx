import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import {
  ArrowDownLeft, ArrowUpRight, ChevronLeft, ChevronRight, CircleCheck,
  Coins, Database, Gauge, Layers, Timer,
} from "lucide-react";
import { APP_DISPLAY_NAME, AppGlyph } from "@/components/shell/AppGlyph";
import {
  fmtInt,
  formatEstimatedTokensPerSecond,
  formatFirstTokenSeconds,
  formatOutputTokensPerSecond,
  formatTokensCompact,
  getLocaleFromLanguage,
  isSessionLogRequest,
} from "@/components/usage/format";
import { useMoneyFormat } from "@/hooks/useMoneyFormat";
import type { AppId } from "@/types";
import { isAgyUsagePending, isUnpricedUsage, type RequestLog } from "@/types/usage";

export function appName(id: string) {
  return APP_DISPLAY_NAME[id as AppId] ?? id;
}

function Value({ icon, label, value, unit, title }: {
  icon: ReactNode;
  label: string;
  value: string;
  unit?: string;
  title?: string;
}) {
  return (
    <div className="island-stat" title={title ?? label + " · " + value}>
      <span>{icon}<span>{label}</span></span>
      <strong>{value}{unit && <small>{unit}</small>}</strong>
    </div>
  );
}

export function UsageReadings({
  appType, cost, tokens, requests, input, output, hitRate, successRate, breakdown,
}: {
  appType?: string;
  cost: string;
  tokens: string;
  requests: string;
  input: string;
  output: string;
  hitRate: string;
  successRate: string;
  breakdown: string;
}) {
  const { t } = useTranslation();
  const name = appType ? appName(appType) : t("floatBar.allApps");
  return (
    <div className="island-details">
      <div className="island-legend">
        <strong title={name}>
          {appType ? <AppGlyph app={appType as AppId} size={14} badgeClassName="hidden" /> : <Layers />}
          <span>{name}</span>
        </strong>
        <span className="island-scope-cost">{cost}</span>
        <span title={breakdown}>{tokens} tk · {requests}</span>
      </div>
      <div className="island-stats">
        <Value icon={<ArrowDownLeft color="#7dd3fc" />} label={t("usage.freshInput")}
          value={input} title={breakdown} />
        <Value icon={<ArrowUpRight color="#fda4af" />} label={t("usage.outputTokens")}
          value={output} title={breakdown} />
        <Value icon={<Database color="#fcd34d" />} label={t("usage.cacheHitRate")} value={hitRate} />
        <Value icon={<CircleCheck color="#4ade80" />} label={t("usage.successRate")} value={successRate} />
      </div>
    </div>
  );
}

/** The clipboard and the bar use the same timing, missing-price and estimation rules. */
export function useRequestReading(log?: RequestLog) {
  const { t, i18n } = useTranslation();
  const { money, currency } = useMoneyFormat();
  if (!log) return null;
  const locale = getLocaleFromLanguage(i18n.language);
  const date = new Date(log.createdAt * 1000);
  const time = date.toLocaleTimeString(locale, { hour12: false });
  const timestamp = date.toLocaleString(locale, { hour12: false });
  const first = formatFirstTokenSeconds(log.firstTokenMs);
  const firstToken = first ? (isSessionLogRequest(log) ? "≈" : "") + first : "—";
  const exact = formatOutputTokensPerSecond(log);
  const estimate = exact == null ? formatEstimatedTokensPerSecond(log) : null;
  const speed = exact ?? (estimate ? "≈" + estimate : "—");
  const costState = isAgyUsagePending(log) ? "…" : isUnpricedUsage(log) ? t("usage.unpriced") : null;
  const prefix = log.costOrigin === "estimated" ? "≈" : "";
  const cost = costState ?? prefix + money(log.totalCostUsd, 4);
  const output = fmtInt(log.outputTokens, locale);
  const client = appName(log.appType);
  const success = log.statusCode >= 200 && log.statusCode < 300;
  const model = log.model || log.requestModel || t("common.unknown");
  const status = t("usage.statusCode") + " " + log.statusCode;
  const text = [
    [timestamp, client, model, status, t(`usage.origin.${log.costOrigin}`)],
    [t("usage.firstToken") + " " + firstToken, t("usage.speed") + " " + speed + (speed === "—" ? "" : " tok/s")],
    [t("usage.outputTokens") + " " + output + " tokens", t("usage.cost") + " " + (costState ?? prefix + money(log.totalCostUsd, 6) + " " + currency)],
  ].map((line) => line.join(" · ")).join("\n");
  return {
    time, timestamp, firstToken, speed, cost, client, success, model, status, text,
    output: formatTokensCompact(log.outputTokens, locale),
    exactOutput: output, appType: log.appType, statusCode: log.statusCode,
  };
}

export function RecentReadings({
  request, error, pending, index, count, onSelect,
}: {
  request: ReturnType<typeof useRequestReading>;
  error: boolean;
  pending: boolean;
  index: number;
  count: number;
  onSelect: (index: number) => void;
}) {
  const { t } = useTranslation();
  if (!request) {
    const message = pending ? "…" : error ? t("usage.requestLoadFailed") : t("floatBar.noRecent");
    return <span className="island-message" data-tauri-drag-region title={message}>{message}</span>;
  }
  const { time, timestamp, firstToken, speed, client, model, cost, success, status } = request;
  return (
    <div className="island-details">
      <div className="island-legend">
        <strong className="island-model" title={client + " · " + model + " · " + status}>
          <AppGlyph app={request.appType as AppId} size={14} badgeClassName="hidden" />
          <span className="island-model-name">{model}</span>
          {!success && <b className="island-error">{request.statusCode}</b>}
        </strong>
        <span title={timestamp}>{time} · {index + 1}/{count}</span>
        <div className="island-history-nav">
          <button type="button" title={t("floatBar.older")} disabled={index + 1 >= count}
            onClick={() => onSelect(index + 1)}><ChevronLeft /></button>
          <span>{client}</span>
          <button type="button" title={t("floatBar.newer")} disabled={index === 0}
            onClick={() => onSelect(index - 1)}><ChevronRight /></button>
        </div>
      </div>
      <div className="island-stats">
        <Value icon={<Timer color="#64e1da" />} label={t("usage.firstToken")} value={firstToken}
          title={t("usage.firstTokenHelpTitle")} />
        <Value icon={<Gauge color="#b69eff" />} label={t("usage.speed")} value={speed}
          unit={speed === "—" ? undefined : "tok/s"} title={t("usage.speedHelpTitle")} />
        <Value icon={<ArrowUpRight color="#fda4af" />} label={t("usage.outputTokens")} value={request.output}
          title={t("usage.outputTokens") + " " + request.exactOutput} />
        <Value icon={<Coins color="#4ade80" />} label={t("usage.cost")} value={cost} title={request.text} />
      </div>
    </div>
  );
}
