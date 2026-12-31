import React from "react";
import ReactDOM from "react-dom/client";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { invoke } from "@tauri-apps/api/core";
import "./index.css";
import { syncLanguageFromSettings } from "./i18n";
import { QueryClientProvider } from "@tanstack/react-query";
import { acceptSettings, queryClient, useSettingsQuery } from "@/lib/query";
import { MODELS_DEV_SYNC_CONFIG_QUERY_KEY } from "@/lib/modelsDev";
import { usageKeys } from "@/lib/query/usage";
import type { Settings } from "@/types";
import { useTauriEvent } from "@/hooks/useTauriEvent";
import { ErrorBoundary } from "@/components/ErrorBoundary";
import { installGlobalErrorHandlers } from "@/lib/frontendLogger";
import { initializeInputModality } from "@/lib/inputModality";
import { initializeWindowActivity } from "@/lib/windowActivity";

installGlobalErrorHandlers();
initializeInputModality();

function isFloatBar() {
  try {
    return getCurrentWindow().label === "float_bar";
  } catch {
    return false;
  }
}

// Only load the dashboard (charts, settings and tables) in the main WebView.
const float = isFloatBar();
const WindowContent = float
  ? React.lazy(() => import("./components/float-bar/FloatBar").then(({ FloatBar }) => ({ default: FloatBar })))
  : React.lazy(() => import("./App"));

if (float) {
  document.documentElement.classList.add("float-window");
  document.body.classList.add("float-window");
} else {
  initializeWindowActivity();
}

function LocalizedWindow() {
  const { data } = useSettingsQuery();
  React.useEffect(() => {
    syncLanguageFromSettings(data?.language);
  }, [data?.language]);
  React.useEffect(() => {
    if (float && data?.floatBarEnabled === false) {
      void invoke("release_hidden_float").catch((error) =>
        console.debug("Could not release hidden float bar", error),
      );
    }
  }, [data?.floatBarEnabled]);
  useTauriEvent<boolean>("model-pricing-changed", (pricesChanged) => {
    void queryClient.invalidateQueries({ queryKey: MODELS_DEV_SYNC_CONFIG_QUERY_KEY });
    if (pricesChanged) {
      void queryClient.invalidateQueries({ queryKey: usageKeys.pricing() });
      void queryClient.invalidateQueries({ queryKey: usageKeys.all });
    }
  });
  useTauriEvent<Settings>("settings-changed", acceptSettings);
  return (
    <React.Suspense fallback={null}>
      <WindowContent />
    </React.Suspense>
  );
}

try {
  const ua = navigator.userAgent || "";
  const plat = (navigator.platform || "").toLowerCase();
  const isMac = /mac/i.test(ua) || plat.includes("mac");
  if (isMac) {
    document.body.classList.add("is-mac");
  }
} catch {
  // ignore
}

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <QueryClientProvider client={queryClient}>
      <ErrorBoundary>
        <LocalizedWindow />
      </ErrorBoundary>
    </QueryClientProvider>
  </React.StrictMode>,
);

