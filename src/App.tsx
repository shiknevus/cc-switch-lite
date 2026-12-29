import { emit, emitTo } from "@tauri-apps/api/event";
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { invoke } from "@tauri-apps/api/core";
import { focusManager } from "@tanstack/react-query";
import { UsageDashboard } from "@/components/usage/UsageDashboard";
import { ThemeProvider, useTheme } from "@/components/theme-provider";
import { TooltipProvider } from "@/components/ui/tooltip";
import { Toaster } from "@/components/ui/sonner";
import { useSettings } from "@/hooks/useSettings";
import { Button } from "@/components/ui/button";
import { Monitor, Moon, Sun, Globe, PanelTop } from "lucide-react";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { syncLanguageFromSettings } from "@/i18n";
import { settingsApi } from "@/lib/api/settings";
import { toast } from "@/lib/toast";
import { extractErrorMessage } from "@/utils/errorUtils";
import { WindowControlsContext } from "@/components/shell/AppPageHeader";
import { WindowControls } from "@/components/shell/WindowControls";
import { queryClient, settingsKeys } from "@/lib/query";
import { useTauriEvent } from "@/hooks/useTauriEvent";
import { hasUnsavedChanges } from "@/lib/unsavedChanges";

export default function App() {
  return (
    <ThemeProvider defaultTheme="system" storageKey="cc-switch-lite-theme">
      <TooltipProvider delayDuration={0} skipDelayDuration={0}>
        <Dashboard />
      </TooltipProvider>
      <Toaster />
    </ThemeProvider>
  );
}

function Dashboard() {
  const { t, i18n } = useTranslation();
  const { theme, setTheme } = useTheme();
  const { settings, autoSaveSettings } = useSettings();

  useTauriEvent("float-bar-status-changed", () => {
    void queryClient.invalidateQueries({ queryKey: settingsKeys.all });
  });

  const [parked, setParked] = useState(false);
  useTauriEvent<boolean>("main-window-parked", (hidden) => {
    focusManager.setFocused(hidden ? false : undefined);
    setParked(hidden);
    if (!hidden) void queryClient.invalidateQueries({ queryKey: settingsKeys.all });
  });

  // Keep quick reopen instant. Never discard a draft or interrupt an open dialog.
  useEffect(() => {
    if (!parked) return;
    const timer = window.setTimeout(() => {
      if (hasUnsavedChanges() || queryClient.isMutating() ||
          document.querySelector('[role="dialog"], [role="alertdialog"]')) return;
      void invoke("release_hidden_main").catch((error) => {
        console.debug("Could not release hidden dashboard", error);
      });
    }, 15_000);
    return () => window.clearTimeout(timer);
  }, [parked]);

  // 只在后端设置变化时套用主题
  useEffect(() => {
    const savedTheme = settings?.theme;
    if (
      savedTheme === "light" ||
      savedTheme === "dark" ||
      savedTheme === "system"
    ) {
      setTheme(savedTheme);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [settings?.theme]);

  const applyAutoLaunch = async (enabled: boolean, silent: boolean) => {
    const previousEnabled = settings?.launchOnStartup ?? false;
    const previousSilent = settings?.silentStartup ?? false;
    try {
      await settingsApi.setAutoLaunch(enabled, silent);
    } catch (error) {
      toast.error(
        t("settings.autoLaunchFailed", {
          defaultValue: "设置开机自启失败：{{error}}",
          error: extractErrorMessage(error),
        }),
      );
      return;
    }
    const saved = await autoSaveSettings({
      launchOnStartup: enabled,
      silentStartup: silent,
    });
    if (!saved) {
      try {
        await settingsApi.setAutoLaunch(previousEnabled, previousSilent);
      } catch (rollbackError) {
        console.error(
          "Failed to roll back auto-launch after settings persistence failure",
          rollbackError,
        );
      }
    }
  };

  const handleLanguageChange = async (lang: string) => {
    if (lang === i18n.language) return;
    syncLanguageFromSettings(lang);
    await i18n.changeLanguage(lang);
    void autoSaveSettings({ language: lang });
    void emit("app-language-changed", { language: lang });
    void emitTo("float_bar", "app-language-changed", { language: lang });
  };

  const cycleTheme = () => {
    const nextTheme = theme === "dark" ? "light" : theme === "light" ? "system" : "dark";
    setTheme(nextTheme);
    void autoSaveSettings({ theme: nextTheme });
  };

  const toggleFloatBar = async () => {
    try {
      await invoke<boolean>("toggle_float_bar");
    } catch (e) {
      console.debug("Toggle float bar error:", e);
    }
  };

  const extraActions = (
    <div className="flex items-center gap-1 ps-1 border-s border-border">
      {/* 桌面悬浮顶栏快捷开关 */}
      <Button
        variant="ghost"
        size="icon"
        className={`h-7 w-7 transition-colors ${
          settings?.floatBarEnabled
            ? "text-purple-400 hover:text-purple-300 bg-purple-500/10"
            : "text-fg-3 hover:text-fg"
        }`}
        onClick={toggleFloatBar}
        title={
          settings?.floatBarEnabled
            ? t("floatBar.disableHint", { defaultValue: "隐藏桌面悬浮顶栏" })
            : t("floatBar.enableHint", { defaultValue: "显示桌面悬浮顶栏" })
        }
      >
        <PanelTop className="h-4 w-4" />
      </Button>

      {/* 语言切换 */}
      <DropdownMenu modal={false}>
        <DropdownMenuTrigger asChild>
          <Button
            variant="ghost"
            size="icon"
            className="h-7 w-7 text-fg-3 hover:text-fg"
            title={t("settings.language", { defaultValue: "Language" })}
          >
            <Globe className="h-4 w-4" />
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent align="end" className="w-32 bg-surface border-border">
          <DropdownMenuItem onClick={() => handleLanguageChange("zh")}>
            简体中文
          </DropdownMenuItem>
          <DropdownMenuItem onClick={() => handleLanguageChange("zh-TW")}>
            繁體中文
          </DropdownMenuItem>
          <DropdownMenuItem onClick={() => handleLanguageChange("en")}>
            English
          </DropdownMenuItem>
          <DropdownMenuItem onClick={() => handleLanguageChange("ja")}>
            日本語
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>

      {/* 主题切换（深色 → 浅色 → 跟随系统） */}
      <Button
        variant="ghost"
        size="icon"
        className="h-7 w-7 text-fg-3 hover:text-fg"
        onClick={cycleTheme}
        title={
          theme === "dark"
            ? t("settings.themeSwitchLight", { defaultValue: "Switch to light" })
            : theme === "light"
              ? t("settings.themeSwitchSystem", { defaultValue: "Switch to system" })
              : t("settings.themeSwitchDark", { defaultValue: "Switch to dark" })
        }
      >
        {theme === "dark" ? (
          <Sun className="h-4 w-4" />
        ) : theme === "light" ? (
          <Monitor className="h-4 w-4" />
        ) : (
          <Moon className="h-4 w-4" />
        )}
      </Button>
    </div>
  );

  return (
    <WindowControlsContext.Provider value={<WindowControls />}>
      <div className="flex h-screen w-screen flex-col bg-bg text-fg select-text overflow-hidden">
        {/* 主体用量仪表盘 */}
        <div className="min-h-0 flex-1 overflow-y-auto overflow-x-auto">
          <UsageDashboard
            refreshIntervalMs={settings?.usageDashboardRefreshIntervalMs}
            onRefreshIntervalChange={(usageDashboardRefreshIntervalMs) => {
              return autoSaveSettings({ usageDashboardRefreshIntervalMs });
            }}
            sessionAutoSyncEnabled={settings?.sessionAutoSyncEnabled ?? true}
            settingsReady={settings != null}
            onSessionAutoSyncEnabledChange={(sessionAutoSyncEnabled) => {
              return autoSaveSettings({ sessionAutoSyncEnabled });
            }}
            minimizeToTrayOnClose={settings?.minimizeToTrayOnClose ?? true}
            onMinimizeToTrayOnCloseChange={(minimizeToTrayOnClose) => {
              return autoSaveSettings({ minimizeToTrayOnClose });
            }}
            launchOnStartup={settings?.launchOnStartup ?? false}
            onLaunchOnStartupChange={(launchOnStartup) => {
              void applyAutoLaunch(launchOnStartup, settings?.silentStartup ?? false);
            }}
            silentStartup={settings?.silentStartup ?? false}
            onSilentStartupChange={(silentStartup) => {
              if (settings?.launchOnStartup) {
                void applyAutoLaunch(true, silentStartup);
              } else {
                void autoSaveSettings({ silentStartup });
              }
            }}
            floatBarEnabled={settings?.floatBarEnabled ?? true}
            onFloatBarEnabledChange={async (next) => {
              try {
                await invoke("toggle_float_bar", { enabled: next });
                return true;
              } catch (error) {
                console.debug("Float bar toggle error:", error);
                return false;
              }
            }}
            floatBarAutoHide={settings?.floatBarAutoHide ?? true}
            onFloatBarAutoHideChange={async (next) => {
              const saved = await autoSaveSettings({ floatBarAutoHide: next });
              if (saved) void emitTo("float_bar", "float-bar-settings-changed");
              return saved;
            }}
            usageDisplay={settings?.usageDisplay}
            onUsageDisplayChange={async (usageDisplay) => {
              const saved = await autoSaveSettings({ usageDisplay });
              if (saved) void emitTo("float_bar", "float-bar-settings-changed");
              return saved;
            }}
            headerExtraActions={extraActions}
          />
        </div>
      </div>
    </WindowControlsContext.Provider>
  );
}
