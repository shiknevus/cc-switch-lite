import { invoke } from "@tauri-apps/api/core";

export type AuthProvider =
  | "codex_oauth" | "github_copilot" | "claude_official" | "xai_oauth"
  | "kimi_oauth" | "dsh_account" | "stepcode_oauth" | "agy_oauth"
  | "workbuddy_account" | "codebuddy_oauth" | "qoder_oauth" | "grokbuild_desktop_account";

export type LoginMethod = "browser" | "device_code" | "cli" | "current";
export type Region = "cn" | "global";

export interface LoginRequest {
  provider: AuthProvider;
  method: LoginMethod;
  region?: Region;
  githubDomain?: string;
  targetId?: string;
}

export interface LoginInfo {
  id: string;
  provider: AuthProvider;
  url: string | null;
  userCode: string | null;
  expiresAt: number;
}

export interface AccountPreferences {
  openBrowser: boolean;
  autoRefresh: boolean;
  showInIsland: boolean;
}

export interface QuotaLimit {
  name: string;
  remainingPercent: number | null;
  remaining: number | null;
  total: number | null;
  unit: string | null;
  resetsAt: number | null;
  unlimited: boolean;
}

export interface Account {
  id: string;
  provider: AuthProvider;
  login: string;
  region: Region;
  domain: string | null;
  linked: boolean;
  plan: string | null;
  quota: { limits: QuotaLimit[]; fetchedAt: number } | null;
  error: string | null;
  attemptedAt: number | null;
}

export interface AccountStatus {
  accounts: Account[];
  selectedId: string | null;
  preferences: AccountPreferences;
  login: LoginInfo | null;
  revision: number;
}

export const accountsApi = {
  status: () => invoke<AccountStatus>("auth_get_status"),
  start: (request: LoginRequest) => invoke<string | null>("auth_start_login", { request }),
  cancel: (flowId: string) => invoke<void>("auth_cancel_login", { flowId }),
  open: (flowId: string) => invoke<void>("auth_open_login", { flowId }),
  submit: (flowId: string, code: string) => invoke<void>("auth_submit_code", { flowId, code }),
  select: (accountId: string) => invoke<void>("auth_set_default_account", { accountId }),
  remove: (accountId: string) => invoke<void>("auth_remove_account", { accountId }),
  save: (preferences: AccountPreferences) => invoke<void>("auth_save_preferences", { preferences }),
  refresh: (accountId: string, force: boolean) => invoke<void>("auth_refresh_quota", { accountId, force }),
  openCenter: () => invoke<void>("auth_open_center"),
  takeOpenRequest: () => invoke<boolean>("auth_take_open_request"),
};
