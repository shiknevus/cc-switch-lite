import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { useQuery } from "@tanstack/react-query";
import { usageApi } from "@/lib/api/usage";
import { settingsApi } from "@/lib/api/settings";
import { usageKeys } from "@/lib/query/usage";
import { toast } from "@/lib/toast";
import { QueryNotice } from "./QueryNotice";
import { Loader2 } from "lucide-react";
import {
  Sheet,
  SheetBody,
  SheetContent,
  SheetDescription,
  SheetHeader,
  SheetTitle,
} from "@/components/ui/sheet";
import { Button } from "@/components/ui/button";
import { HelpTip } from "@/components/ui/help-tip";
import { Switch } from "@/components/ui/switch";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import type { AppType } from "@/types/usage";
import { formatRelativeTime, getResolvedLang, joinNames } from "./format";

interface UsageDataSourcesSheetProps {
  detectedApps: readonly AppType[];
  open: boolean;
  onOpenChange: (open: boolean) => void;
  sessionAutoSyncEnabled: boolean;
  onSessionAutoSyncEnabledChange?: (next: boolean) => void;
  /** 「刚刚同步」「N 分钟前同步」；还没手动同步过时为空 */
  syncedLabel?: string;
  lastSyncAt?: number | null;
  syncing: boolean;
  onSyncNow: () => void;
  rebuildingCodex: boolean;
  /** 只负责打开确认框；确认框里写清后果 */
  onRebuildCodex: () => void;
  rebuildingAgy: boolean;
  onRebuildAgy: () => void;
}

function SourceCard({
  title,
  help,
  trailing,
  children,
}: {
  title: string;
  help: { title: string; body: string };
  trailing?: ReactNode;
  children?: ReactNode;
}) {
  return (
    <section className="flex flex-col gap-3 rounded-panel border border-border px-4 py-3.5">
      <div className="flex items-center gap-2">
        <div className="flex min-w-0 flex-1 items-center gap-0.5">
          <h3 className="m-0 truncate text-strong font-semibold text-fg-1">
            {title}
          </h3>
          <HelpTip title={help.title}>{help.body}</HelpTip>
        </div>
        {trailing}
      </div>
      {children}
    </section>
  );
}

function StorageSection() {
  const { t } = useTranslation();
  const query = useQuery({
    queryKey: usageKeys.storage(),
    queryFn: usageApi.getUsageStorageInfo,
    staleTime: 0,
  });
  const info = query.data;
  const openFolder = async () => {
    try {
      await settingsApi.openAppConfigFolder();
    } catch (error) {
      toast.error(String(error));
    }
  };
  return (
    <SourceCard
      title={t("usage.storage.title")}
      help={{ title: t("usage.storage.title"), body: t("usage.storage.help") }}
      trailing={
        <Button type="button" variant="quiet" size="compact" onClick={openFolder}>
          {t("usage.modelsDevAutoSync.openFolder")}
        </Button>
      }
    >
      <QueryNotice query={query} />
      {query.isLoading && <Loader2 className="h-4 w-4 animate-spin" />}
      {info && (
        <div className="flex flex-col gap-2 text-caption text-fg-2">
          {info.scanIssues.length > 0 && (
            <section className="flex flex-col gap-1 rounded-control bg-subtle px-3 py-2">
              <h4 className="font-medium text-fg-1">{t("usage.storage.scanIssues")}</h4>
              {info.scanIssues.map((issue, index) => (
                <div key={issue.source + index}>
                  <p className="text-warning-text">{t("usage.storage.scanIssue", { ...issue })}</p>
                  {issue.firstError && (
                    <p className="select-text break-all">{issue.firstError}</p>
                  )}
                </div>
              ))}
              {info.scanIssues.some((issue) => issue.deferredFiles > 0) && (
                <p>{t("usage.storage.deferred")}</p>
              )}
            </section>
          )}
          <p>{t("usage.storage.retention", { days: info.retentionDays })}</p>
          {info.inheritedHistory && <p>{t("usage.storage.inherited")}</p>}
          <dl className="flex flex-col gap-1 rounded-control bg-subtle px-3 py-2">
            {(["databasePath", "pricingPath", "restoreDir"] as const).map((key) => (
              <div key={key}>
                <dt className="font-medium text-fg-1">{t(`usage.storage.${key}`)}</dt>
                <dd className="select-text break-all">{info[key]}</dd>
              </div>
            ))}
          </dl>
          <p>{t("usage.storage.pending", { count: info.pendingCosts })}</p>
          {info.legacyAggregates > 0 && (
            <p>{t("usage.storage.legacy", { count: info.legacyAggregates })}</p>
          )}
          {(["unverifiedReplays", "agyOverlap", "fallbackPairs"] as const).map((key) => {
            const review = info[key];
            if (!review.count) return null;
            return (
              <details key={key}>
                <summary className="cursor-pointer text-warning-text">
                  {t(`usage.storage.${key}`, { count: review.count })}
                </summary>
                <p className="my-1">{t("usage.storage.examples")}</p>
                <ul className="max-h-36 select-text space-y-1 overflow-y-auto break-all">
                  {review.examples.map((item) => <li key={item}>{item}</li>)}
                </ul>
              </details>
            );
          })}
        </div>
      )}
    </SourceCard>
  );
}

/** 「数据来源」抽屉：会话日志扫描与用量维护。 */
export function UsageDataSourcesSheet({
  detectedApps,
  open,
  onOpenChange,
  sessionAutoSyncEnabled,
  onSessionAutoSyncEnabledChange,
  syncedLabel,
  lastSyncAt,
  syncing,
  onSyncNow,
  rebuildingCodex,
  onRebuildCodex,
  rebuildingAgy,
  onRebuildAgy,
}: UsageDataSourcesSheetProps) {
  const { t, i18n } = useTranslation();
  const coveredApps = joinNames(
    detectedApps.map((app) => APP_DISPLAY_NAME[app]),
    getResolvedLang(i18n),
  );
  const cadence = sessionAutoSyncEnabled
    ? t("usage.sources.cadenceOn")
    : t("usage.sources.cadenceOff");
  const effectiveSyncedLabel =
    syncedLabel ??
    (lastSyncAt == null
      ? undefined
      : t("usage.sources.lastSynced", {
          time: formatRelativeTime(lastSyncAt, t, Date.now()),
        }));

  return (
    <Sheet open={open} onOpenChange={onOpenChange}>
      <SheetContent
        width={400}
        closeLabel={t("common.close")}
        dismissOnOutsideClick
      >
        <SheetHeader className="pb-3">
          <SheetTitle>{t("usage.dataSources")}</SheetTitle>
          <SheetDescription className="sr-only">
            {t("usage.dataSources")}
          </SheetDescription>
        </SheetHeader>
        <SheetBody className="flex flex-col gap-3 border-t border-border">
          <SourceCard
            title={t("usage.sources.scanTitle")}
            help={{
              title: t("usage.sources.scanHelpTitle"),
              body: t("usage.sources.scanHelp"),
            }}
            trailing={
              <Switch
                checked={sessionAutoSyncEnabled}
                onCheckedChange={(value) =>
                  onSessionAutoSyncEnabledChange?.(value)
                }
                aria-label={t("usage.sources.scanTitle")}
              />
            }
          >
            <ul className="m-0 flex list-none flex-col gap-1 rounded-control bg-subtle px-3 py-2.5 text-caption text-fg-2">
              {detectedApps.length > 0 && (
                <li>
                  {t("usage.sources.coverage", {
                    count: detectedApps.length,
                    apps: coveredApps,
                  })}
                </li>
              )}
              <li>
                {effectiveSyncedLabel
                  ? `${cadence} · ${effectiveSyncedLabel}`
                  : cadence}
              </li>
            </ul>
            <div className="flex justify-end">
              <Button
                type="button"
                variant="neutral"
                size="compact"
                disabled={syncing || rebuildingCodex || rebuildingAgy}
                onClick={onSyncNow}
              >
                {syncing && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
                {t("usage.sessionSync.syncNow")}
              </Button>
            </div>
          </SourceCard>

          {open && <StorageSection />}

          {detectedApps.includes("codex") && (
            <SourceCard
              title={t("usage.rebuildCodex.title")}
              help={{
                title: t("usage.sources.codexHelpTitle"),
                body: t("usage.rebuildCodex.description"),
              }}
            >
              <p className="m-0 text-caption text-fg-2">
                {t("usage.rebuildCodex.warning")}
              </p>
              <div className="flex justify-end">
                <Button
                  type="button"
                  variant="neutral"
                  size="compact"
                  disabled={rebuildingCodex || rebuildingAgy || syncing}
                  onClick={onRebuildCodex}
                >
                  {rebuildingCodex && (
                    <Loader2 className="h-3.5 w-3.5 animate-spin" />
                  )}
                  {t("usage.rebuildCodex.actionEllipsis")}
                </Button>
              </div>
            </SourceCard>
          )}

          {detectedApps.includes("agy") && (
            <SourceCard
              title={t("usage.rebuildAgy.title")}
              help={{
                title: t("usage.sources.agyHelpTitle"),
                body: t("usage.rebuildAgy.description"),
              }}
            >
              <p className="m-0 text-caption text-fg-2">
                {t("usage.rebuildAgy.warning")}
              </p>
              <div className="flex justify-end">
                <Button
                  type="button"
                  variant="neutral"
                  size="compact"
                  disabled={rebuildingAgy || rebuildingCodex || syncing}
                  onClick={onRebuildAgy}
                >
                  {rebuildingAgy && (
                    <Loader2 className="h-3.5 w-3.5 animate-spin" />
                  )}
                  {t("usage.rebuildAgy.actionEllipsis")}
                </Button>
              </div>
            </SourceCard>
          )}
        </SheetBody>
      </SheetContent>
    </Sheet>
  );
}
