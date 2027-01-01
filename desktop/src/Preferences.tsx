import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { getVersion } from "@tauri-apps/api/app";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { check, type Update } from "@tauri-apps/plugin-updater";
import { relaunch } from "@tauri-apps/plugin-process";
import { motion, useReducedMotion } from "motion/react";
import {
  Check,
  Download,
  Globe2,
  Monitor,
  Moon,
  Palette,
  RefreshCw,
  Sun,
} from "lucide-react";
import "./prefs.css";

type Lang = "zh" | "en";
type Settings = {
  language: "system" | Lang;
  appearance: "system" | "dark" | "light";
  accent: "system" | "custom";
  color: string;
  automatic: boolean;
};
const key = "lumaarc.preferences.v1";
const validColor = (value: unknown): value is string =>
  typeof value === "string" && /^#[a-f0-9]{6}$/i.test(value);

function load(): Settings {
  let obj: Partial<Settings> = {};
  try {
    obj = JSON.parse(localStorage.getItem(key) || "{}") ?? {};
  } catch {
    /* Defaults on first run. */
  }
  return {
    language:
      obj.language === "zh" || obj.language === "en" ? obj.language : "system",
    appearance:
      obj.appearance === "dark" || obj.appearance === "light"
        ? obj.appearance
        : "system",
    accent: obj.accent === "custom" ? "custom" : "system",
    color: validColor(obj.color) ? obj.color : "#5274e8",
    automatic: obj.automatic !== false,
  };
}

function ink(color: string) {
  const [r, g, b] = [1, 3, 5].map((i) => {
    const v = parseInt(color.slice(i, i + 2), 16) / 255;
    return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b > 0.179 ? "#000000" : "#ffffff";
}

type Phase =
  | "idle"
  | "checking"
  | "latest"
  | "available"
  | "downloading"
  | "verifying"
  | "installing"
  | "restart"
  | "error";
function useUpdates(enabled: boolean) {
  const [version, setVersion] = useState("1.3.1");
  const [phase, setPhase] = useState<Phase>("idle");
  const [release, setRelease] = useState<Update | null>(null);
  const [progress, setProgress] = useState({ loaded: 0, total: 0 });
  const active = useRef<Update | null>(null);
  const mounted = useRef(false);
  const busy = useRef(false);
  const native = isTauri();

  useEffect(() => {
    mounted.current = true;
    if (native)
      void getVersion()
        .then(setVersion)
        .catch(() => {});
    return () => {
      mounted.current = false;
      void active.current?.close().catch(() => {});
      active.current = null;
    };
  }, [native]);

  const refresh = useCallback(
    async (silent: boolean) => {
      if (!native || busy.current || (silent && active.current)) return;
      busy.current = true;
      setPhase("checking");
      try {
        const next = await check({ timeout: 20000 });
        if (!mounted.current) {
          await next?.close();
          return;
        }
        void active.current?.close().catch(() => {});
        active.current = next;
        setRelease(next);
        setPhase(next ? "available" : "latest");
      } catch {
        setPhase(silent ? "idle" : "error");
      } finally {
        busy.current = false;
      }
    },
    [native],
  );

  useEffect(() => {
    if (!enabled || !native) return;
    const run = () => void refresh(true);
    const startup = window.setTimeout(run, 2200);
    const repeat = window.setInterval(run, 6 * 60 * 60 * 1000);
    return () => {
      clearTimeout(startup);
      clearInterval(repeat);
    };
  }, [enabled, native, refresh]);

  async function install() {
    if (!release || busy.current) return;
    busy.current = true;
    try {
      if (phase === "restart") {
        await relaunch();
        return;
      }
      let loaded = 0,
        total = 0,
        last = 0;
      setProgress({ loaded, total });
      setPhase("downloading");
      // The official plugin verifies the configured signing key before install.
      await release.downloadAndInstall((event) => {
        if (event.event === "Started") total = event.data.contentLength || 0;
        else if (event.event === "Progress") {
          loaded += event.data.chunkLength;
          if (performance.now() - last < 80) return;
          last = performance.now();
        } else setPhase("verifying");
        setProgress({ loaded, total });
      });
      setPhase("installing");
      try {
        await relaunch();
      } catch {
        setPhase("restart");
      }
    } catch {
      setPhase(phase === "restart" ? "restart" : "error");
    } finally {
      busy.current = false;
    }
  }

  return { phase, release, progress, install, refresh, version, native };
}

export function usePreferences() {
  const [options, setOptions] = useState(load);
  const [osLanguage, setOsLanguage] = useState(navigator.language);
  const [osColor, setOsColor] = useState<string | null>(null);
  const [osDark, setOsDark] = useState(
    () => matchMedia("(prefers-color-scheme: dark)").matches,
  );
  const [saveFailed, setSaveFailed] = useState(false);
  const updates = useUpdates(options.automatic);
  const systemLang: Lang = /^zh([-_]|$)/i.test(osLanguage) ? "zh" : "en";
  const lang: Lang =
    options.language === "system" ? systemLang : options.language;
  const dark =
    options.appearance === "system" ? osDark : options.appearance === "dark";
  const accent =
    options.accent === "custom"
      ? options.color
      : osColor || (dark ? "#819aff" : "#4368d9");
  const t = useCallback(
    (zh: string, en: string) => (lang === "zh" && zh ? zh : en),
    [lang],
  );
  const change = useCallback(
    (patch: Partial<Settings>) => setOptions((s) => ({ ...s, ...patch })),
    [],
  );

  useEffect(() => {
    try {
      localStorage.setItem(key, JSON.stringify(options));
      setSaveFailed(false);
    } catch {
      setSaveFailed(true);
    }
  }, [options]);

  useEffect(() => {
    const media = matchMedia("(prefers-color-scheme: dark)");
    let disposed = false,
      pending = false;
    async function sync() {
      setOsDark(media.matches);
      if (pending || document.hidden) return;
      if (!isTauri()) {
        setOsLanguage(navigator.language);
        return;
      }
      pending = true;
      const [color, locale] = await Promise.all([
        options.accent === "system"
          ? invoke<string | null>("system_accent").catch(() => null)
          : null,
        options.language === "system"
          ? invoke<string | null>("system_locale").catch(() => null)
          : null,
      ]);
      pending = false;
      if (disposed) return;
      if (validColor(color)) setOsColor(color);
      setOsLanguage(locale || navigator.language);
    }
    void sync();
    const timer =
      isTauri() &&
      (options.accent === "system" || options.language === "system")
        ? window.setInterval(sync, 15000)
        : undefined;
    media.addEventListener("change", sync);
    document.addEventListener("visibilitychange", sync);
    window.addEventListener("focus", sync);
    window.addEventListener("languagechange", sync);
    return () => {
      disposed = true;
      window.clearInterval(timer);
      media.removeEventListener("change", sync);
      document.removeEventListener("visibilitychange", sync);
      window.removeEventListener("focus", sync);
      window.removeEventListener("languagechange", sync);
    };
  }, [options.accent, options.language]);

  useLayoutEffect(() => {
    const root = document.documentElement;
    root.lang = lang === "zh" ? "zh-CN" : "en";
    root.dataset.theme = dark ? "dark" : "light";
    root.style.colorScheme = root.dataset.theme;
    root.style.setProperty("--accent", accent);
    root.style.setProperty("--accent-on", ink(accent));
    root.style.setProperty(
      "--accent-ink",
      "color-mix(in srgb, var(--accent) 55%, var(--text))",
    );
  }, [dark, accent, lang]);
  return {
    options,
    change,
    lang,
    dark,
    accent,
    t,
    updates,
    saveFailed,
    version: updates.version,
    updateAvailable: !!updates.release,
  };
}

export function Preferences({
  prefs: p,
}: {
  prefs: ReturnType<typeof usePreferences>;
}) {
  const { options: o, t, change, updates: u } = p;
  const reduce = useReducedMotion();
  const working = [
    "checking",
    "downloading",
    "verifying",
    "installing",
  ].includes(u.phase);
  const { loaded, total } = u.progress;
  const downloaded = (loaded / 1048576).toFixed(1);
  const percent = total
    ? Math.min(100, Math.round((100 * loaded) / total))
    : null;
  const status = {
    idle: u.native
      ? ""
      : t("请在桌面应用中检查更新", "Check for updates in the desktop app."),
    latest: t("已是最新版本", "Up to date"),
    checking: t("正在检查更新…", "Checking for updates…"),
    downloading:
      t("正在下载", "Downloading") +
      " · " +
      (percent == null ? downloaded + " MB" : percent + "%"),
    verifying: t(
      "正在校验签名并安装…",
      "Verifying the signature and installing…",
    ),
    installing: t("正在重启…", "Restarting…"),
    available: t("发现新版本", "Update available"),
    error: u.release
      ? t("更新未完成，请重试。", "Update incomplete. Try again.")
      : t(
          "无法检查更新，请稍后重试。",
          "Could not check for updates. Try again later.",
        ),
    restart: t("更新已安装，请重启应用。", "Installed. Restart to finish."),
  }[u.phase];
  return (
    <motion.section
      className="la-prefs"
      aria-label={t("偏好设置", "Preferences")}
      initial={reduce ? false : { opacity: 0, y: 4 }}
      animate={{ opacity: 1, y: 0 }}
      transition={{ duration: 0.16 }}
    >
      <div className="pref-group">
        <h3>
          <Palette size={16} />
          {t("外观", "Appearance")}
        </h3>
        <div className="pref-row">
          <span>{t("主题", "Theme")}</span>
          <div
            className="pref-segments"
            role="group"
            aria-label={t("主题", "Theme")}
          >
            {(
              [
                ["system", Monitor, t("跟随系统", "System")],
                ["light", Sun, t("浅色", "Light")],
                ["dark", Moon, t("深色", "Dark")],
              ] as const
            ).map(([value, Icon, label]) => (
              <button
                key={value}
                aria-pressed={o.appearance === value}
                onClick={() => change({ appearance: value })}
              >
                <Icon size={14} />
                {label}
              </button>
            ))}
          </div>
        </div>
        <div className="pref-row">
          <span>{t("强调色", "Accent color")}</span>
          <div
            className="pref-colors"
            role="group"
            aria-label={t("强调色", "Accent color")}
          >
            <button
              aria-pressed={o.accent === "system"}
              onClick={() => change({ accent: "system" })}
            >
              {o.accent === "system" && <Check size={14} />}
              {t("跟随系统", "System")}
            </button>
            <label className="pref-picker">
              <input
                type="color"
                value={o.color}
                aria-label={t("选择自定义颜色", "Choose custom color")}
                onChange={(e) =>
                  change({ accent: "custom", color: e.target.value })
                }
              />
            </label>
            <button
              aria-pressed={o.accent === "custom"}
              onClick={() => change({ accent: "custom" })}
            >
              {o.accent === "custom"
                ? o.color.toUpperCase()
                : t("自定义", "Custom")}
            </button>
          </div>
        </div>
        <label className="pref-row">
          <span>
            <Globe2 size={15} />
            {t("语言", "Language")}
          </span>
          <select
            value={o.language}
            onChange={(e) =>
              change({ language: e.target.value as Settings["language"] })
            }
          >
            <option value="system">{t("跟随系统", "System")}</option>
            <option value="zh">简体中文</option>
            <option value="en">English</option>
          </select>
        </label>
        {p.saveFailed && (
          <p role="alert">
            {t("无法保存偏好设置", "Could not save preferences.")}
          </p>
        )}
      </div>
      <div className="pref-group">
        <h3>
          <RefreshCw size={16} />
          {t("软件更新", "Software updates")}
        </h3>
        <div className="pref-row">
          <span>LumaArc · v{u.version}</span>
          <button
            className="pref-check"
            disabled={working || !u.native || u.phase === "restart"}
            onClick={() => void u.refresh(false)}
          >
            {t("检查更新", "Check for updates")}
          </button>
        </div>
        <label className="pref-row">
          <span>{t("后台自动检查更新", "Check automatically")}</span>
          <input
            type="checkbox"
            role="switch"
            checked={o.automatic}
            onChange={(e) => change({ automatic: e.target.checked })}
          />
        </label>
        <div role="status" aria-live="polite">
          {status}
        </div>
        {u.release && (
          <div className="pref-release">
            <strong>v{u.release.version}</strong>
            <p>
              {u.release.body ||
                t("此版本未提供更新说明。", "No release notes provided.")}
            </p>
            {u.phase === "downloading" && (
              <progress
                max="100"
                value={percent ?? undefined}
                aria-label={status}
              />
            )}
            <button disabled={working} onClick={() => void u.install()}>
              <Download size={15} />
              {u.phase === "restart"
                ? t("立即重启", "Restart now")
                : t("安装并重启", "Install and restart")}
            </button>
          </div>
        )}
      </div>
    </motion.section>
  );
}
