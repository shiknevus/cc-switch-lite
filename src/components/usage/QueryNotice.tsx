import { useTranslation } from "react-i18next";
import { Notice } from "@/components/ui/notice";
import { Button } from "@/components/ui/button";
import { extractErrorMessage } from "@/utils/errorUtils";

type QueryState = {
  error: unknown;
  dataUpdatedAt: number;
  isFetching: boolean;
  refetch: () => Promise<unknown>;
};

export function QueryNotice({ query }: { query: QueryState }) {
  const { t, i18n } = useTranslation();
  if (!query.error) return null;
  const stale = query.dataUpdatedAt > 0;
  return (
    <Notice
      tone={stale ? "warning" : "danger"}
      title={stale
        ? t("usage.staleData", {
            time: new Date(query.dataUpdatedAt).toLocaleString(i18n.resolvedLanguage),
          })
        : t("usage.queryFailed")}
      actions={
        <Button
          variant="quiet"
          size="compact"
          disabled={query.isFetching}
          onClick={() => void query.refetch()}
        >
          {t("usage.modelsDevRetry")}
        </Button>
      }
    >
      <span role="alert" className="break-words">
        {extractErrorMessage(query.error) || String(query.error)}
      </span>
    </Notice>
  );
}
