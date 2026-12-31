import type { TFunction } from "i18next";
import type { AppId } from "@/types";
import type { Account, AccountStatus, AuthProvider, LoginMethod, QuotaLimit } from "./api/accounts";

interface Service {
  name: string;
  icon: AppId;
  methods: LoginMethod[];
  regions?: boolean;
  planOnly?: boolean;
}

export const services: Record<AuthProvider, Service> = {
  codex_oauth: { name: "ChatGPT · Codex", icon: "codex", methods: ["browser", "device_code", "current"] },
  claude_official: { name: "Claude Code", icon: "claude", methods: ["cli", "current"] },
  github_copilot: { name: "GitHub Copilot", icon: "copilot", methods: ["device_code"] },
  xai_oauth: { name: "xAI · Grok", icon: "grokbuild", methods: ["device_code"] },
  kimi_oauth: { name: "Kimi Code", icon: "kimi", methods: ["device_code"], regions: true },
  dsh_account: { name: "DeepSeek Harness", icon: "dsh", methods: ["browser"] },
  agy_oauth: { name: "Antigravity", icon: "agy", methods: ["current", "cli"] },
  stepcode_oauth: { name: "Step Code", icon: "stepcode", methods: ["device_code", "current"], regions: true },
  workbuddy_account: { name: "WorkBuddy", icon: "workbuddy", methods: ["current"], regions: true },
  codebuddy_oauth: { name: "WorkBuddy Code · CodeBuddy", icon: "codebuddy", methods: ["current", "cli"] },
  qoder_oauth: { name: "Qoder CLI", icon: "qoder", methods: ["cli", "current"], regions: true, planOnly: true },
  grokbuild_desktop_account: { name: "Grok Build Desktop", icon: "grokbuild", methods: ["current"], planOnly: true },
};

export const providers = Object.keys(services) as AuthProvider[];

export function newerAccounts(previous: AccountStatus | undefined, next: AccountStatus) {
  return previous && previous.revision > next.revision ? previous : next;
}

export function quotaAccounts(status?: AccountStatus) {
  return status?.accounts.filter((account) => !services[account.provider].planOnly) ?? [];
}

export function selectedAccount(status?: AccountStatus) {
  const accounts = quotaAccounts(status);
  return accounts.find((account) => account.id === status?.selectedId) ?? accounts[0];
}

export function needsRefresh(account: Account, now: number) {
  if (services[account.provider].planOnly || (!account.linked && account.error === "reauthorize")) return false;
  const last = account.attemptedAt;
  return !last || last > now || now - last >= 5 * 60_000;
}

export function primaryLimit(account?: Account) {
  const limits = account?.quota?.limits ?? [];
  // Prefer the most constrained time window. Credit balances and available
  // reset passes are separate units and must never turn into percentages.
  const metered = limits.filter((limit) => !limit.unlimited && limit.remainingPercent != null);
  return metered.reduce<QuotaLimit | undefined>((lowest, limit) =>
    !lowest || limit.remainingPercent! < lowest.remainingPercent! ? limit : lowest, undefined)
    ?? limits.find((limit) => !limit.unlimited) ?? limits[0];
}

export function limitLabel(name: string, t: TFunction): string {
  const [prefix, suffix] = name.split(" · ");
  if (suffix) return prefix + " · " + limitLabel(suffix, t);
  if (name.startsWith("seven_day_")) {
    const model = name.slice("seven_day_".length);
    return model.charAt(0).toUpperCase() + model.slice(1) + " · " + t("accounts.limits.seven_day");
  }
  if (!/^[a-z0-9_-]+$/.test(name)) return name;
  return t("accounts.limits." + name, { defaultValue: name.replace(/_/g, " ") });
}

export function limitValue(limit: QuotaLimit | undefined, locale: string, compact = false) {
  if (!limit) return "—";
  if (limit.unlimited) return "∞";
  if (limit.remainingPercent != null) {
    const pct = Math.max(0, Math.min(100, limit.remainingPercent));
    if (pct > 0 && pct < 1) return "<1%";
    if (pct < 100 && pct > 99) return ">99%";
    return Math.round(pct) + "%";
  }
  if (limit.remaining == null) return "—";
  const number = limit.remaining.toLocaleString(locale, {
    maximumFractionDigits: 2, notation: compact && Math.abs(limit.remaining) >= 10000 ? "compact" : "standard",
  });
  return limit.unit && limit.unit !== "credits" ? `${number} ${limit.unit}` : number;
}

export function limitDetail(limit: QuotaLimit, locale: string) {
  const fmt = (n: number) => n.toLocaleString(locale, { maximumFractionDigits: 2 });
  return !limit.unlimited && limit.total != null && limit.remaining != null
    ? `${fmt(limit.remaining)} / ${fmt(limit.total)}` : "";
}

export function quotaTime(ms: number, locale: string) {
  return new Date(ms).toLocaleString(locale, {
    month: "short", day: "numeric", hour: "2-digit", minute: "2-digit", hour12: false,
  });
}

export function quotaTone(limit?: QuotaLimit) {
  const left = limit?.remainingPercent;
  if (left == null) return "normal";
  return left <= 10 ? "low" : left <= 25 ? "warn" : "normal";
}

export function errorLabel(error: unknown, t: TFunction) {
  const key = typeof error === "string" && /^[a-zA-Z]+$/.test(error) ? error : "unavailable";
  return t("accounts.errors." + key, { defaultValue: t("accounts.errors.unavailable") });
}

export function maskedLogin(name: string) {
  const at = name.indexOf("@");
  return at > 0 ? name.slice(0, Math.min(2, at)) + "•••" + name.slice(at) : name;
}
