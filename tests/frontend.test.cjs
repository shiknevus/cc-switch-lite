const test = require("node:test");
const assert = require("node:assert/strict");
const path = require("node:path");
const fs = require("node:fs");
const ts = require("typescript");
const { readVersions, checkVersion } = require("../scripts/check-version.cjs");

const read = (file) => fs.readFileSync(path.join(__dirname, "..", file), "utf8");
// Exercise the shipped TypeScript directly without creating .js files beside it.
function load(file, mocks = {}) {
  const { outputText } = ts.transpileModule(read("src/" + file), {
    compilerOptions: {
      target: ts.ScriptTarget.ES2020,
      module: ts.ModuleKind.CommonJS,
      jsx: ts.JsxEmit.ReactJSX,
    },
  });
  const exports = {};
  const resolve = (name) => name in mocks ? mocks[name] : require(name);
  Function("exports", "require", outputText)(exports, resolve);
  return exports;
}

const { resolveUsageRange } = load("lib/usageRange.ts");
for (const zone of ["America/New_York", "Asia/Singapore"]) {
  test("local calendar ranges across spring and autumn in " + zone, () => {
    const previous = process.env.TZ;
    try {
      process.env.TZ = zone;
      for (const now of [new Date(2025, 2, 10, 0, 30), new Date(2025, 10, 2, 23, 30)]) {
        for (const days of [7, 14, 30]) {
          const range = resolveUsageRange({ preset: days + "d" }, +now);
          const from = new Date(range.startDate * 1000);
          assert.equal(from.getHours(), 0);
          assert.equal(from.getMinutes(), 0);
          const calendar = (d) => Date.UTC(d.getFullYear(), d.getMonth(), d.getDate());
          assert.equal((calendar(now) - calendar(from)) / 86400000 + 1, days);
        }
        const sliding = resolveUsageRange({ preset: "1d" }, +now);
        assert.equal(sliding.endDate - sliding.startDate, 86400);
      }
    } finally {
      if (previous === undefined) delete process.env.TZ;
      else process.env.TZ = previous;
    }
  });
}

test("one-second custom selections are not widened", () => {
  assert.deepEqual(resolveUsageRange({ preset: "custom", customStartDate: 123, customEndDate: 123 }),
    { startDate: 123, endDate: 123 });
});

test("explicit zero, missing price, and zero multiplier have different meanings", () => {
  const { isUnpricedUsage } = load("types/usage.ts");
  const row = { statusCode: 200, inputTokens: 100, totalCostUsd: "0", costMultiplier: "1" };
  assert.equal(isUnpricedUsage({ ...row, costOrigin: "unknown" }), true);
  assert.equal(isUnpricedUsage({ ...row, costMultiplier: "0" }), false);
  assert.equal(isUnpricedUsage({ ...row, nativeCostUsd: "0" }), false);
  for (const costOrigin of ["native", "free", "estimated", "legacy"]) {
    assert.equal(isUnpricedUsage({ ...row, costOrigin }), false);
  }
});

test("speed excludes short, failed, burst and untimed requests", () => {
  const fmt = load("components/usage/format.ts");
  const valid = { statusCode: 200, latencyMs: 1200, firstTokenMs: 200, outputTokens: 250 };
  assert.equal(fmt.getOutputTokensPerSecond(valid), 250);
  for (const change of [{ outputTokens: 99 }, { statusCode: 503 }, { firstTokenMs: null },
    { outputTokens: 10001 }, { dataSource: "codex_session" }]) {
    assert.equal(fmt.getOutputTokensPerSecond({ ...valid, ...change }), null);
  }
  assert.equal(fmt.isSpeedEstimateEligible({ ...valid, dataSource: "codex_session", outputTokens: 10 }), true);
  assert.equal(fmt.isSpeedEstimateEligible({ ...valid, dataSource: "claude_session", outputTokens: 10 }), false);
});

test("combined summaries count cache tokens once and weight successes by requests", () => {
  const { aggregateSummaries, summaryCostText } = load("components/usage/usageSummary.ts", {
    "./format": load("components/usage/format.ts"),
  });
  const row = { totalInputTokens: 10, totalOutputTokens: 5, totalCacheCreationTokens: 20,
    totalCacheReadTokens: 90, totalCost: "0.125", estimatedRequests: 1, unpricedRequests: 0, legacyCostRequests: 0 };
  const total = aggregateSummaries([{ ...row, totalRequests: 3, successRate: 100 },
    { ...row, totalRequests: 1, successRate: 0 }]);
  assert.equal(total.successRate, 75);
  assert.equal(total.realTotalTokens, 250);
  assert.equal(total.cacheHitRate, 0.75);
  assert.equal(total.totalCost, "0.250000");
  assert.equal(total.estimatedRequests, 2);
  assert.equal(summaryCostText(total, "$0.25", "unknown"), "≈$0.25");
  assert.equal(summaryCostText({ ...total, unpricedRequests: 1 }, "$0.25", "unknown"), "≈$0.25*");
  assert.equal(summaryCostText({ ...total, unpricedRequests: 4 }, "$0", "unknown"), "unknown");
  assert.equal(summaryCostText({ ...total, estimatedRequests: 0 }, "$0", "unknown"), "$0");
});

test("stale IPC results cannot undo a newer settings event", async () => {
  const calls = [];
  const { settingsApi } = load("lib/api/settings.ts", {
    "@tauri-apps/api/core": { invoke: async (...args) => calls.push(args) },
  });
  const cache = load("lib/query/index.ts", { "@/lib/api/settings": { settingsApi } });
  cache.acceptSettings({ revision: 10, theme: "dark" });
  cache.acceptSettings({ revision: 9, theme: "light" });
  assert.equal(cache.queryClient.getQueryData(cache.settingsKeys.all).theme, "dark");
  await settingsApi.save({ language: "ja" });
  assert.deepEqual(calls, [["save_settings", { settings: { language: "ja" } }]]);
  cache.queryClient.clear();
});

test("filter options use one lightweight command and price cache is independent", async () => {
  const calls = [];
  const { usageApi } = load("lib/api/usage.ts", {
    "@tauri-apps/api/core": { invoke: (...args) => calls.push(args) },
  });
  const queries = load("lib/query/usage.ts", {
    "@tanstack/react-query": { useQuery: (options) => options },
    "@/lib/api/usage": { usageApi },
    "@/lib/usageRange": { resolveUsageRange },
  });
  await queries.useUsageFilterOptions({ preset: "custom", customStartDate: 1, customEndDate: 4 },
    { appType: "all", providerName: "A" }).queryFn();
  assert.deepEqual(calls, [["get_usage_filter_options",
    { startDate: 1, endDate: 4, appType: undefined, providerName: "A" }]]);
  assert.notEqual(queries.usageKeys.pricing()[0], queries.usageKeys.all[0]);
});

test("deferred scans and scan errors never report completion", () => {
  const { syncOutcome } = load("lib/syncStatus.ts");
  const ok = { imported: 0, filesScanned: 2, deferredFiles: 0, errors: [] };
  assert.equal(syncOutcome(ok).warning, false);
  for (const result of [{ ...ok, deferredFiles: 1 }, { ...ok, errors: ["failed"] }, { ...ok, errors: 2 }]) {
    const state = syncOutcome(result);
    assert.equal(state.warning, true);
    assert.equal(state.key, "usage.sessionSync.incomplete");
  }
});

test("errors report stale and missing data separately", () => {
  const { renderToStaticMarkup } = require("react-dom/server");
  const { createElement } = require("react");
  const { QueryNotice } = load("components/usage/QueryNotice.tsx", {
    "react-i18next": { useTranslation: () => ({ t: (key) => key, i18n: { resolvedLanguage: "en" } }) },
    "@/components/ui/notice": { Notice: ({ title, actions, children }) => createElement("div", {}, title, actions, children) },
    "@/components/ui/button": { Button: "button" },
    "@/utils/errorUtils": { extractErrorMessage: (e) => e.message },
  });
  const render = (dataUpdatedAt) => renderToStaticMarkup(createElement(QueryNotice, { query: {
    error: new Error("backend offline"), dataUpdatedAt, isFetching: false, refetch: async () => {},
  } }));
  assert.match(render(0), /usage.queryFailed/);
  assert.match(render(100), /usage.staleData/);
  assert.match(render(100), /backend offline/);
  assert.match(render(0), /button/);
});

test("pre-render theme handles dark, light and the transparent float window", () => {
  const script = read("src/public/startup.js");
  const init = Function("document", "location", "localStorage", "matchMedia", "globalThis", script);
  const run = (search, theme, label = "main") => {
    const classes = new Set();
    init({ documentElement: { classList: {
      add: (k) => classes.add(k), toggle: (k, enabled) => enabled ? classes.add(k) : classes.delete(k),
    } } }, { search, hash: "" }, { getItem: () => theme }, () => ({ matches: true }),
    { __TAURI_INTERNALS__: { metadata: { currentWindow: { label } } } });
    return [...classes];
  };
  assert.deepEqual(run("", "light"), ["light"]);
  assert.deepEqual(run("", "system"), ["dark"]);
  assert.deepEqual(run("?float_bar", "dark"), ["float-window"]);
  assert.deepEqual(run("", "dark", "float_bar"), ["float-window"]);
});

test("release requires one consistent version and a matching tag", () => {
  const files = readVersions();
  const version = checkVersion(files);
  assert.equal(checkVersion(files, "refs/tags/v" + version), version);
  for (const ref of ["", "refs/heads/main", "refs/tags/v1.2.3-rc", "refs/tags/v0.0.0"]) {
    assert.throws(() => checkVersion(files, ref));
  }
  assert.throws(() => checkVersion({ ...files, tauri: { version: "0.0.0" } }));
  for (const key of ["manifest", "lock"]) {
    assert.throws(() => checkVersion({ ...files, [key]: files[key].replaceAll(version, "0.0.0") }));
  }
});

test("catalog preview keeps explicit, manual, and deleted prices ahead of recommendations", () => {
  const { pricingPreview } = load("lib/modelsDev.ts", { "@tauri-apps/api/core": {} });
  const common = { normalizedId: "m", key: "new/m", input: "3", output: "5" };
  const explicit = { normalizedId: "m", key: "chosen/m", input: "0", output: "4" };
  const selected = new Set([common.key,explicit.key]);
  const choose = (keys,manual=[],deleted=[]) =>
    pricingPreview([common,explicit],selected,new Set(keys),manual,deleted).get("m");
  assert.equal(choose([explicit.key]),explicit);
  assert.equal(choose([explicit.key],["m"]),"manual");
  assert.equal(choose([explicit.key],[],["m"]),"deleted");
  assert.equal(choose([common.key,explicit.key]),common);
  assert.equal(choose([]),common);
});

test("minute controls include all 60 seconds without widening explicit second ranges", () => {
  const { withLocalMinute } = load("lib/usageRange.ts");
  const base = new Date(2026, 0, 2, 9, 33, 44).getTime()/1000;
  const start = withLocalMinute(base,"23:59","start");
  const end = withLocalMinute(base,"23:59","end");
  assert.equal(end-start,59);
  assert.equal(new Date(end*1000).getSeconds(),59);
  assert.equal(withLocalMinute(base,"","end"),base);
  assert.equal(withLocalMinute(base,"25:99","start"),base);
  assert.equal(resolveUsageRange({preset:"custom",customStartDate:start,customEndDate:start}).endDate,start);
});

const quotas = load("lib/accountQuota.ts");
test("quota selection stays on a supported account and cannot roll back on a late status", () => {
  const plan = { id: "plan", provider: "qoder_oauth" };
  const a = { id: "first", provider: "codex_oauth" };
  const b = { id: "second", provider: "github_copilot" };
  const current = { accounts: [plan, a, b], selectedId: "second", revision: 6 };
  const older = { ...current, revision: 5, selectedId: "first" };
  assert.equal(quotas.newerAccounts(current, older), current);
  assert.equal(quotas.newerAccounts(undefined, current), current);
  assert.equal(quotas.selectedAccount(current), b);
  assert.equal(quotas.selectedAccount({ ...current, selectedId: "removed" }), a);
  assert.equal(quotas.selectedAccount({ ...current, accounts: [plan] }), undefined);
  assert.deepEqual(quotas.quotaAccounts(current), [a, b]);
  assert.equal(quotas.selectedAccount(), undefined);
});

test("quota updates respect the five-minute interval, expired grants and unsupported plans", () => {
  const account = { provider: "codex_oauth", attemptedAt: 1000 };
  assert.equal(quotas.needsRefresh(account, 300999), false);
  assert.equal(quotas.needsRefresh(account, 301000), true);
  assert.equal(quotas.needsRefresh(account, 999), true);
  const expired = { ...account, error: "reauthorize" };
  assert.equal(quotas.needsRefresh(expired, 500000), false);
  assert.equal(quotas.needsRefresh({ ...expired, linked: true }, 500000), true);
  assert.equal(quotas.needsRefresh({ provider: "grokbuild_desktop_account" }, 500000), false);
  assert.equal(quotas.needsRefresh({ provider: "qoder_oauth" }, 500000), false);
});

test("remaining quota distinguishes exhausted, unknown, unlimited and absolute balances", () => {
  const { primaryLimit, limitValue, limitDetail, quotaTone } = quotas;
  const spent = { name: "five_hour", remainingPercent: 0 };
  const weekly = { name: "seven_day", remainingPercent: 27 };
  const credit = { name: "balance", remaining: 7.5, unit: "CNY" };
  const free = { name: "chat", unlimited: true };
  const choose = (...limits) => primaryLimit({ quota: { limits } });
  assert.equal(choose(free, credit, weekly, spent), spent);
  assert.equal(choose(free, credit, weekly), weekly);
  assert.equal(choose(free, credit), credit);
  assert.equal(choose(free), free);
  assert.equal(limitValue(credit, "en"), "7.5 CNY");
  assert.equal(limitValue(free, "en"), "∞");
  assert.equal(limitValue(spent, "en"), "0%");
  assert.equal(limitValue(choose(), "en"), "—");
  assert.equal(limitValue({ remainingPercent: 99.9 }, "en"), ">99%");
  assert.equal(limitValue({ remainingPercent: 0.4 }, "en"), "<1%");
  assert.equal(limitDetail({ remaining: 0, total: 20 }, "en"), "0 / 20");
  assert.equal(quotaTone(spent), "low");
  assert.equal(quotaTone({ remainingPercent: 25 }), "warn");
  assert.equal(quotaTone(weekly), "normal");
});

test("the island marks cached data and keeps account logins out of the summary and tooltips", () => {
  const { renderToStaticMarkup } = require("react-dom/server");
  const { createElement } = require("react");
  const en = JSON.parse(read("src/i18n/locales/en.json"));
  const t = (key, options = {}) => key.split(".").reduce((v, k) => v?.[k], en) ?? options.defaultValue;
  const modules = {
    "@/lib/accountQuota": quotas,
    "react-i18next": { useTranslation: () => ({ t, i18n: { language: "en" } }) },
    "@/components/usage/format": { getLocaleFromLanguage: () => "en" },
    "./QuotaLines.css": {},
  };
  const lines = load("components/accounts/QuotaLines.tsx", modules);
  const { QuotaReading, AccountQuota } = load("components/float-bar/AccountQuota.tsx", {
    ...modules, "@/components/accounts/QuotaLines": lines, "@/lib/api/accounts": {},
    "@/components/shell/AppGlyph": { AppGlyph: () => null },
  });
  const account = {
    id: "id", provider: "codex_oauth", login: "private@example.com", error: "noQuota",
    quota: { fetchedAt: 60000, limits: [
      { name: "five_hour", remainingPercent: 12 }, { name: "seven_day", remainingPercent: 0 },
    ] },
  };
  const render = (component, props) => renderToStaticMarkup(createElement(component, props));
  for (const mini of [true, false]) {
    const reading = render(QuotaReading, { account, mini });
    assert.match(reading, /≈0%/);
    assert.doesNotMatch(reading, /private@example.com/);
  }
  assert.equal(render(QuotaReading, { mini: true }), "");
  const controller = { status: { accounts: [account] }, selected: account, busy: new Set() };
  const panel = render(AccountQuota, { controller });
  assert.doesNotMatch(panel, /private@example.com/);
  assert.match(panel, /pr•••@example.com/);
  assert.match(panel, /aria-valuenow="0"/);
  assert.ok(panel.includes(en.accounts.stale));
  assert.ok(panel.includes(en.accounts.errors.noQuota));
  assert.equal(quotas.errorLabel("https://example.org/secret?code=example", t), en.accounts.errors.unavailable);
});

test("all account methods and backend errors have localized messages", () => {
  const source = read("src-tauri/src/accounts/model.rs");
  const variants = (name) => [...source.split("pub enum " + name + " {")[1].split("}")[0].matchAll(/(\w+),/g)].map(m => m[1]);
  const snake = (key) => key.replace(/([a-z])([A-Z])/g, "$1_$2").toLowerCase();
  assert.deepEqual(quotas.providers.slice().sort(), variants("Provider").map(snake).sort());
  const messages = variants("AuthError").map(name => name[0].toLowerCase() + name.slice(1));
  for (const locale of ["zh", "zh-TW", "ja", "en"]) {
    const { accounts } = JSON.parse(read("src/i18n/locales/" + locale + ".json"));
    assert.deepEqual(Object.keys(accounts.errors).sort(), messages.slice().sort());
    for (const key of messages) assert.ok(accounts.errors[key].trim());
    for (const service of Object.values(quotas.services)) {
      for (const method of service.methods) assert.ok(accounts.methods[method].trim());
    }
    for (const preference of ["autoRefresh", "openBrowser", "showInIsland"]) {
      assert.ok(accounts[preference].trim() && accounts[preference + "Hint"].trim());
    }
  }
});

test("translated labels resolve in all four locales and include their interpolation data", () => {
  const locales = ["zh", "zh-TW", "en", "ja"].map((name) =>
    JSON.parse(read("src/i18n/locales/" + name + ".json")),
  );
  const files = fs.readdirSync(path.join(__dirname, "../src"), { recursive: true });
  const failures = [];
  for (const file of files.filter((name) => /\.tsx?$/.test(name))) {
    const tree = ts.createSourceFile(file, read("src/" + file), ts.ScriptTarget.ESNext, true);
    function visit(node) {
      if (ts.isCallExpression(node) && /^(?:\w+\.)?(?:t|label)$/.test(node.expression.getText()) &&
          node.arguments.length && ts.isStringLiteral(node.arguments[0])) {
        const [key, args] = node.arguments;
        const labels = locales.map((locale) =>
          key.text.split(".").reduce((value, part) => value?.[part], locale),
        );
        const parameters = labels.map((label) =>
          [...String(label).matchAll(/\{\{\s*(\w+)/g)].map((m) => m[1]).sort(),
        );
        const names = parameters[0];
        // An identifier or a spread can contain computed interpolation values.
        // For literal option objects, require every named variable explicitly.
        const missing = names.length && (!args || ts.isStringLiteral(args) ||
          (ts.isObjectLiteralExpression(args) && !args.properties.some(ts.isSpreadAssignment) &&
            names.some((name) => !args.properties.some((p) => p.name?.getText() === name))));
        if (missing || labels.some((v) => typeof v !== "string" || !v.trim()) ||
            parameters.some((p) => p.join() !== names.join())) {
          failures.push(file + " " + key.text);
        }
      }
      ts.forEachChild(node, visit);
    }
    visit(tree);
  }
  assert.deepEqual(failures, []);
});

test("the native command list matches the commands called by the renderer", () => {
  const files = fs.readdirSync(path.join(__dirname, "../src"), { recursive: true });
  const calls = new Set();
  for (const file of files.filter((name) => /\.tsx?$/.test(name))) {
    const code = read("src/" + file);
    for (const [, command] of code.matchAll(/\binvoke(?:<[^;(\n]+>)?\s*\(\s*"(\w+)"/g)) {
      calls.add(command);
    }
  }
  const handlers = read("src-tauri/src/lib.rs").split(".invoke_handler(tauri::generate_handler![")[1].split("])")[0];
  const registered = [...handlers.matchAll(/::(\w+)\s*,/g)].map((m) => m[1]);
  assert.ok(registered.length > 0);
  assert.deepEqual(registered.sort(), [...calls].sort());
});
