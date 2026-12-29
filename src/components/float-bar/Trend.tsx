import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Coins, Cpu } from "lucide-react";
import { formatTokensCompact, getLocaleFromLanguage } from "@/components/usage/format";
import { useMoneyFormat } from "@/hooks/useMoneyFormat";
import { useUsageTrends } from "@/lib/query/usage";
import type { DailyStats, UsageRangeSelection } from "@/types/usage";
import { appName } from "./Readings";

type Metric = "cost" | "tokens";

function reading(row: DailyStats, metric: Metric) {
  // totalTokens in the trend API excludes cache reads and writes.
  return metric === "cost" ? Number(row.totalCost) || 0 :
    row.totalInputTokens + row.totalOutputTokens + row.totalCacheReadTokens + row.totalCacheCreationTokens;
}

export function Trend({ range, metric, appType }: {
  range: UsageRangeSelection;
  metric: Metric;
  appType?: string;
}) {
  const { t, i18n } = useTranslation();
  const { money } = useMoneyFormat();
  const [cursor, setCursor] = useState<number | null>(null);
  const all = range.preset === "all";
  const { data, isError, isPending, isPlaceholderData } = useUsageTrends(
    all ? { preset: "30d" } : range, { appType }, { compact: true },
  );
  const rows = isPlaceholderData || isError ? [] : data ?? [];
  const values = rows.map((row) => reading(row, metric));
  const count = values.length;
  const cost = metric === "cost";
  const locale = getLocaleFromLanguage(i18n.language);
  const format = (amount: number) => cost ? money(amount, amount > 0 && amount < 0.1 ? 4 : 2) :
    formatTokensCompact(amount, locale);
  const max = Math.max(0, ...values);
  const mean = values.reduce((sum, value) => sum + value, 0) / (count || 1);
  const hasData = rows.some((row) => row.requestCount > 0);
  const pending = isPending || isPlaceholderData;
  const title = t(cost ? "floatBar.costTrend" : "floatBar.tokenTrend");
  const scope = appType ? appName(appType) + " · " : "";
  // Both hourly and calendar buckets are returned as local RFC 3339 timestamps.
  const seconds = count > 1
    ? (Date.parse(rows[1].date) - Date.parse(rows[0].date)) / 1000 : 1;
  const day = all || seconds >= 23 * 3600;
  const stamp = (date: string) => day ? date.slice(5, 10).replace("-", "/") :
    date.slice(11, seconds < 60 ? 19 : 16);
  const step = day ? t("floatBar.dayStep") : seconds >= 60
    ? t("floatBar.minuteStep", { n: seconds / 60 }) : t("floatBar.secondStep", { n: seconds });
  const start = count ? stamp(rows[0].date) : "";
  const point = cursor === null || !count ? null : Math.round(cursor * (count - 1));
  const x = (i: number) => count === 1 ? 500 : i * 1000 / (count - 1);
  const y = (i: number) => 46 - (values[i] / (max || 1)) * 42;
  const line = values.map((_, i) => x(i).toFixed(2) + "," + y(i).toFixed(2)).join(" ");
  const message = pending ? "…" : isError ? t("floatBar.trendFailed") : t("usage.noData");

  return (
    <div className="island-trend" data-metric={metric}>
      <div className="island-legend">
        <strong title={scope + title}>
          {cost ? <Coins /> : <Cpu />}
          <span>{scope}{title}</span>
        </strong>
        <span>{t("floatBar.average")} <b>{hasData ? format(mean) : "—"}</b></span>
        <span>{t("floatBar.peak")} <b>{hasData ? format(max) : "—"}</b></span>
      </div>
      {!hasData ? <div className="island-message" role="status">{message}</div> :
        <div
          className="island-plot"
          onPointerMove={(event) => {
            const rect = event.currentTarget.getBoundingClientRect();
            setCursor(Math.max(0, Math.min(1, (event.clientX - rect.left) / rect.width)));
          }}
          onPointerLeave={() => setCursor(null)}
        >
          <div className="island-graph">
            <svg viewBox="0 0 1000 50" preserveAspectRatio="none" role="img"
              aria-label={[scope + title, start, step, t("floatBar.peak") + " " + format(max)].join(" · ")}>
              <defs>
                <linearGradient id="island-fill" x2="0" y2="1">
                  <stop stopColor="currentColor" stopOpacity=".24" />
                  <stop offset="1" stopColor="currentColor" stopOpacity=".02" />
                </linearGradient>
              </defs>
              <line x2="1000" y1="46" y2="46" stroke="#ffffff25" />
              <line x2="1000" y1="23" y2="23" stroke="#ffffff12" strokeDasharray="4 6" />
              <polygon points={"0,46 " + line + " 1000,46"} fill="url(#island-fill)" />
              <polyline points={line} fill="none" stroke="currentColor" strokeWidth="1.55"
                vectorEffect="non-scaling-stroke" strokeLinejoin="round" strokeLinecap="round" />
            </svg>
            {point !== null && <i className="island-marker" style={{ left: x(point) / 10 + "%" }} />}
            <i className="island-tip" style={{ left: x(point ?? count - 1) / 10 + "%",
              top: y(point ?? count - 1) * 2 + "%" }} />
          </div>
          <div className="island-axis">
            <span>{start}</span>
            <span>{point === null ? (all ? t("usage.preset30d") + " · " : "") + step :
              stamp(rows[point].date) + " · " + format(values[point])}</span>
            <span>{t("floatBar.now")}</span>
          </div>
        </div>}
    </div>
  );
}
