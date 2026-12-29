import { Monitor, Terminal } from "lucide-react";
import type { AppId } from "@/lib/api";
import { cn } from "@/lib/utils";

export const APP_DISPLAY_NAME: Record<AppId, string> = {
  claude: "Claude Code",
  "claude-desktop": "Claude Desktop",
  codex: "Codex",
  gemini: "Gemini CLI",
  grokbuild: "Grok Build",
  opencode: "OpenCode",
  openclaw: "OpenClaw",
  hermes: "Hermes",
  pi: "Pi",
  mcode: "MiniMax Code",
  dsh: "DeepSeek Harness",
  kimi: "Kimi Code",
  agy: "Antigravity",
  omp: "Oh My Pi",
  copilot: "Copilot CLI",
  workbuddy: "WorkBuddy",
  codebuddy: "CodeBuddy",
  zcode: "ZCode",
  qoder: "Qoder CLI",
  stepcode: "Step Code",
};

const APP_ICONS: Partial<Record<AppId, string>> = {
  "claude": new URL("../../icons/extracted/claude.svg", import.meta.url).href,
  "claude-desktop": new URL("../../icons/extracted/claude.svg", import.meta.url).href,
  "codex": new URL("../../icons/extracted/openai.svg", import.meta.url).href,
  "gemini": new URL("../../icons/extracted/gemini.svg", import.meta.url).href,
  "grokbuild": new URL("../../icons/extracted/grok.svg", import.meta.url).href,
  "opencode": new URL("../../icons/extracted/opencode-logo-light.svg", import.meta.url).href,
  "openclaw": new URL("../../icons/extracted/claw.svg", import.meta.url).href,
  "hermes": new URL("../../icons/extracted/hermes.png", import.meta.url).href,
  "mcode": new URL("../../icons/extracted/minimax.svg", import.meta.url).href,
  "dsh": new URL("../../icons/extracted/deepseek.svg", import.meta.url).href,
  "kimi": new URL("../../icons/extracted/kimi.svg", import.meta.url).href,
  "agy": new URL("../../icons/extracted/antigravity.svg", import.meta.url).href,
  "copilot": new URL("../../icons/extracted/githubcopilot.svg", import.meta.url).href,
  "qoder": new URL("../../icons/extracted/qoder.svg", import.meta.url).href,
  "zcode": new URL("../../icons/extracted/zcode.png", import.meta.url).href,
  "stepcode": new URL("../../icons/extracted/stepfun.svg", import.meta.url).href,
};

const MONOCHROME_ICONS = new Set<AppId>(["codex", "grokbuild", "opencode", "copilot"]);

const APP_BADGE_ICON: Partial<Record<AppId, typeof Terminal>> = {
  claude: Terminal,
  "claude-desktop": Monitor,
};

interface AppGlyphProps {
  app: AppId;
  size?: number;
  badgeClassName?: string;
  className?: string;
}

export function AppGlyph({
  app,
  size = 16,
  badgeClassName,
  className,
}: AppGlyphProps) {
  const BadgeIcon = APP_BADGE_ICON[app];
  return (
    <span
      aria-hidden="true"
      className={cn(
        "relative inline-flex shrink-0 items-center justify-center",
        className,
      )}
      style={{ width: size + 2, height: size + 2 }}
    >
      {APP_ICONS[app] ? (
        <img
          alt=""
          src={APP_ICONS[app]}
          width={size}
          height={size}
          className={MONOCHROME_ICONS.has(app) ? "app-glyph-monochrome" : undefined}
        />
      ) : (
        <span className="font-semibold leading-none" style={{ fontSize: size * 0.8 }}>
          {app === "pi" ? "π" : APP_DISPLAY_NAME[app]?.[0] ?? "?"}
        </span>
      )}
      {BadgeIcon && (
        <span
          className={cn(
            "absolute -bottom-1 -right-1 flex h-[11px] w-[11px] items-center justify-center rounded-[3px] bg-sidebar text-fg-2",
            badgeClassName,
          )}
        >
          <BadgeIcon className="h-[9px] w-[9px]" strokeWidth={3} />
        </span>
      )}
    </span>
  );
}
