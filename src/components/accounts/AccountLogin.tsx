import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Copy, ExternalLink, Loader2, Plus, X } from "lucide-react";
import { AppGlyph } from "@/components/shell/AppGlyph";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { accountsApi, type Account, type AuthProvider, type LoginInfo, type LoginRequest, type Region } from "@/lib/api/accounts";
import { errorLabel, providers, services } from "@/lib/accountQuota";
import { toast } from "@/lib/toast";

interface LoginProps {
  target?: Account;
  flow: LoginInfo | null;
  starting: boolean;
  start: (request: LoginRequest) => void;
  onReset: () => void;
}

export function AccountLogin({ target, flow, starting, start, onReset }: LoginProps) {
  const { t } = useTranslation();
  const [provider, setProvider] = useState<AuthProvider>(target?.provider ?? "codex_oauth");
  const [region, setRegion] = useState<Region>(target?.region ?? "cn");
  const [domain, setDomain] = useState(target?.domain ?? "");
  const service = services[provider];
  const methods = service.methods.filter((method) => !target || target.linked || method !== "current");
  const clientOnly = methods.length === 1 && methods[0] === "current";
  return (
    <div className="space-y-3 rounded-panel border border-border bg-subtle/50 p-4">
      <div className="flex items-center gap-2">
        <h3 className="min-w-0 flex-1 truncate text-body font-semibold">
          {flow ? t("accounts.waitingFor", { service: services[flow.provider].name })
            : target ? t("accounts.reconnectFor", { login: target.login }) : t("accounts.add")}
        </h3>
        {target && !flow && (
          <Button variant="quiet" size="icon-compact" onClick={onReset} aria-label={t("common.cancel")}><X size={14} /></Button>
        )}
      </div>
      {flow ? <PendingLogin key={flow.id} flow={flow} /> : (
        <>
          <div className="flex gap-2">
            <Select value={provider} disabled={!!target || starting}
              onValueChange={(value: AuthProvider) => { setProvider(value); setRegion("cn"); }}>
              <SelectTrigger className="min-w-0 flex-1" aria-label={t("accounts.service")}>
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {providers.map((id) => (
                  <SelectItem value={id} key={id}>
                    <span className="flex items-center gap-2">
                      <AppGlyph app={services[id].icon} badgeClassName="hidden" />{services[id].name}
                    </span>
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
            {service.regions && (
              <Select value={region} onValueChange={(r: Region) => setRegion(r)} disabled={!!target || starting}>
                <SelectTrigger aria-label={t("accounts.region")} className="w-auto min-w-28 gap-2"><SelectValue /></SelectTrigger>
                <SelectContent>
                  <SelectItem value="cn">{t("accounts.cn")}</SelectItem>
                  <SelectItem value="global">{t("accounts.global")}</SelectItem>
                </SelectContent>
              </Select>
            )}
          </div>
          {provider === "github_copilot" && (
            <Input value={domain} disabled={!!target || starting} placeholder={t("accounts.domain")} aria-label={t("accounts.domain")}
              onChange={(event) => setDomain(event.target.value)} />
          )}
          <p className="text-caption leading-5 text-fg-2">
            {provider === "agy_oauth" ? t("accounts.agyHint") :
              provider === "codebuddy_oauth" ? t("accounts.codebuddyHint") :
              clientOnly ? t("accounts.clientHint", { service: service.name }) :
                methods.includes("cli") ? t("accounts.cliHint", { service: service.name }) :
                  methods.includes("current") ? t("accounts.linkHint") : t("accounts.onlineHint")}
            {service.planOnly && " " + t("accounts.planOnly")}
          </p>
          <div className="flex flex-wrap gap-2">
            {methods.map((method, index) => (
              <Button key={method} size="compact" variant={index ? "neutral" : "solid"} disabled={starting}
                onClick={() => start({ provider, method, region, targetId: target?.id,
                  githubDomain: provider === "github_copilot" ? domain.trim() : undefined })}>
                {index === 0 && (starting ? <Loader2 size={14} className="animate-spin" /> : <Plus size={14} />)}
                {provider === "stepcode_oauth" && method === "device_code" ? t("accounts.methods.browser")
                  : t("accounts.methods." + method)}
              </Button>
            ))}
          </div>
        </>
      )}
    </div>
  );
}

function PendingLogin({ flow }: { flow: LoginInfo }) {
  const { t } = useTranslation();
  const [code, setCode] = useState("");
  const [now, setNow] = useState(Date.now);
  const [error, setError] = useState("");
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, []);
  const remaining = Math.max(0, Math.ceil((flow.expiresAt - now) / 1000));
  const run = async (operation: Promise<unknown>) => {
    setError("");
    try { await operation; } catch (e) { setError(errorLabel(e, t)); }
  };
  const copy = async (text: string) => {
    try {
      await navigator.clipboard.writeText(text);
      toast.success(t("accounts.copied"));
    } catch { setError(t("prompts.copyFailed")); }
  };
  return (
    <div className="space-y-3">
      <div className="flex items-center gap-2 text-caption text-fg-2" role="status">
        <Loader2 size={14} className="shrink-0 animate-spin" />
        {flow.provider === "codebuddy_oauth" ? t("accounts.terminalHint") :
          flow.url ? flow.userCode ? t("accounts.codeHint") : t("accounts.browserHint") : t("accounts.connecting")}
        <span className="ms-auto tabular-nums">{Math.floor(remaining / 60)}:{String(remaining % 60).padStart(2, "0")}</span>
      </div>
      {flow.userCode && (
        <div className="flex items-center justify-center gap-3 rounded-control border border-border bg-surface p-2">
          <code className="select-all text-xl font-semibold tracking-widest">{flow.userCode}</code>
          <Button size="icon-compact" variant="quiet" onClick={() => void copy(flow.userCode!)}
            aria-label={t("accounts.copyCode")} title={t("accounts.copyCode")}><Copy size={15} /></Button>
        </div>
      )}
      {(flow.provider === "claude_official" || flow.provider === "agy_oauth") && flow.url && (
        <div className="flex gap-2">
          <Input value={code} onChange={(e) => setCode(e.target.value)} type="password" placeholder={t("accounts.pasteCode")}
            aria-label={t("accounts.pasteCode")} />
          <Button size="regular" variant="neutral" disabled={!code.trim()}
            onClick={() => { void run(accountsApi.submit(flow.id, code)); setCode(""); }}>{t("common.confirm")}</Button>
        </div>
      )}
      {error && <div className="text-caption text-danger-text" role="alert">{error}</div>}
      <div className="flex flex-wrap gap-2">
        {flow.url && (
          <>
            <Button size="compact" onClick={() => void run(accountsApi.open(flow.id))}>
              <ExternalLink size={14} />{t("accounts.openLink")}
            </Button>
            <Button size="compact" variant="neutral" onClick={() => void copy(flow.url!)}>
              <Copy size={14} />{t("accounts.copyLink")}
            </Button>
          </>
        )}
        <Button size="compact" className="ms-auto" variant="quiet" onClick={() => void run(accountsApi.cancel(flow.id))}>
          {t("common.cancel")}
        </Button>
      </div>
    </div>
  );
}
