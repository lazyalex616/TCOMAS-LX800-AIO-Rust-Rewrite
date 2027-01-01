import { invoke } from "@tauri-apps/api/core";
import { useEffect, useState, useRef, type ReactNode } from "react";
import { motion, useReducedMotion } from "motion/react";
import {
  Activity,
  ArchiveRestore,
  ArrowUpRight,
  Check,
  ChevronDown,
  CircleDashed,
  ChevronRight,
  LayoutGrid,
  FileVideo,
  Image as Picture,
  Layers,
  LoaderCircle,
  Aperture,
  Moon,
  Plus,
  Power,
  Search,
  Settings2,
  SlidersHorizontal,
  Trash2,
  X,
} from "lucide-react";
import { Preferences, usePreferences } from "./Preferences";
import { Dial } from "./Display";
import { Button } from "./components/ui/button";
import { Switch } from "./components/ui/switch";
import {
  initial,
  isClock,
  leaf,
  native,
  panel,
  pick,
  type Status,
  type Config,
  type Offline,
  type Asset,
  type Light,
} from "./bridge";

function Field({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="row">
      <span>{label}</span>
      {children}
    </div>
  );
}
function Toggle({
  label,
  value,
  change,
}: {
  label: string;
  value: boolean;
  change: (v: boolean) => void;
}) {
  return (
    <Field label={label}>
      <Switch aria-label={label} checked={value} onCheckedChange={change} />
    </Field>
  );
}
const minLight = 25;
function Range({
  label,
  value,
  onChange,
}: {
  label: string;
  value: number;
  onChange: (n: number) => void;
}) {
  const [v, set] = useState(value);
  const fill = ((v - minLight) * 100) / (100 - minLight);
  useEffect(() => set(value), [value]);
  return (
    <div className="range">
      <Field label={label}>
        <span className="num">{v}%</span>
      </Field>
      <input
        type="range"
        style={{
          background: `linear-gradient(to right,var(--accent) ${fill}%,var(--track) ${fill}%)`,
        }}
        min={minLight}
        max={100}
        aria-label={label}
        value={v}
        onChange={(e) => set(+e.target.value)}
        onPointerUp={(e) => onChange(+e.currentTarget.value)}
        onKeyUp={(e) => onChange(+e.currentTarget.value)}
      />
    </div>
  );
}
type Tab = "display" | "service" | "offline" | "prefs";
const localAssets: Asset[] = ["clock", "lime"].map((source) => ({
  source,
  name: source,
  thumb: null,
  group: 1,
}));
export default function App() {
  const prefs = usePreferences(),
    { lang, t } = prefs;
  const [tab, setTab] = useState<Tab>("display"),
    [assets, setAssets] = useState(localAssets),
    [filter, search] = useState(""),
    [group, setGroup] = useState(0);
  const [state, set] = useState(() => ({
      ...initial,
      rate: Math.max(
        1,
        Math.min(
          30,
          Math.round(Number(localStorage.getItem("preview-rate")) || 30),
        ),
      ),
    })),
    [cfg, config] = useState<Config>({
      source: "clock",
      overlay: 0,
      fps: 30,
      rotation: 90,
    });
  const [online, connect] = useState(false),
    [busy, wait] = useState(false),
    [error, fail] = useState(""),
    [notice, notify] = useState("");
  const [draft, edit] = useState(String(state.rate)),
    [off, setOff] = useState<Offline>(initial.offline),
    [files, setFiles] = useState(["clock", ""]);
  const timer = useRef<number>(0),
    loading = useRef(false);
  const [img, image] = useState(""),
    [expanded, expand] = useState(false);
  const offline = tab === "offline";
  const source = offline ? files[off.mode] || "" : cfg.source;
  const clock = isClock(source) && !offline;
  const active = state.service === "running";
  const hw = online && !busy;
  const installed = online && ["running", "stopped"].includes(state.service);
  const valid = /^([1-9]|[12][0-9]|30)$/.test(draft);
  const name = (a: Asset) =>
    a.source === "clock"
      ? t("石墨时钟", "Graphite")
      : a.source === "lime"
        ? t("青柠时钟", "Lime")
        : a.name;
  const selected = assets.find((a) => a.source === source);
  const label =
    offline && !source
      ? off.mode === 2
        ? t("熄屏", "Display off")
        : t("选择动画", "Choose animation")
      : offline && source === "clock"
        ? t("月亮待机图", "Moon standby")
        : selected
          ? name(selected)
          : leaf(source);
  const api = <T,>(a: string, p?: object) => panel<T>(a, lang, p);
  useEffect(() => {
    if (!native) return;
    let current = true;
    api<Status>("status")
      .then((s) => {
        if (!current) return;
        connect(true);
        if (!online) {
          if (s.service === "missing") s.rate = state.rate;
          if (sequence.current) s.rate = state.rate;
          set(s);
          if (!sequence.current) edit(String(s.rate));
          setOff(s.offline);
          config({
            source: s.source,
            rotation: s.rotation,
            overlay: s.overlay,
            fps: s.fps,
          });
        }
      })
      .catch((e) => {
        if (!String(e).includes("ENGINE_UNAVAILABLE")) fail(String(e));
      });
    api<{ assets: Asset[] }>("gallery")
      .then(({ assets: a }) => {
        if (current)
          setAssets((old) => [
            ...old.filter(
              (item) =>
                item.group === 4 &&
                !a.some((next) => next.source === item.source),
            ),
            ...a,
          ]);
      })
      .catch(() => {});
    return () => {
      current = false;
    };
  }, [lang]);
  useEffect(() => {
    let current = true;
    image("");
    if (!source || clock) return;
    if (online)
      api<{ image: string }>("preview", {
        ...cfg,
        source: offline && source === "clock" ? "standby" : source,
        overlay: offline ? 0 : cfg.overlay,
        rotation: offline ? 0 : cfg.rotation,
      })
        .then((r) => {
          if (current) image(r.image);
        })
        .catch((e) => {
          if (current) fail(String(e));
        });
    else if (native && source !== "clock") invokeImage();
    async function invokeImage() {
      try {
        const url = await invoke<string>("media_image", { path: source });
        if (current) image(url);
      } catch (e) {
        if (current) fail(String(e));
      }
    }
    return () => {
      current = false;
    };
  }, [source, online, clock, offline, cfg, lang]);
  useEffect(() => {
    if (!notice) return;
    const id = setTimeout(() => notify(""), 3000);
    return () => clearTimeout(id);
  }, [notice]);
  async function act(a: string, p?: object) {
    if (loading.current) return;
    loading.current = true;
    wait(true);
    fail("");
    notify("");
    try {
      let s = await api<Status>(a, p);
      if (a === "install" && !installed && valid && s.rate !== Number(draft)) {
        s = await api<Status>("rate", { rate: Number(draft) });
      }
      set(s);
      notify(
        a === "offline" && p && "upload" in p && p.upload
          ? t("已写入并读回校验", "Written and verified")
          : t("已应用", "Applied"),
      );
    } catch (e) {
      fail(String(e));
    } finally {
      loading.current = false;
      wait(false);
    }
  }
  const sequence = useRef(0),
    writes = useRef(Promise.resolve());
  function rate(value: string, delay = 280) {
    edit(value);
    clearTimeout(timer.current);
    const id = ++sequence.current;
    if (!/^([1-9]|[12][0-9]|30)$/.test(value)) return;
    timer.current = window.setTimeout(() => {
      timer.current = 0;
      writes.current = writes.current.then(async () => {
        if (id !== sequence.current) return;
        try {
          const n = Number(value);
          if (installed) {
            const saved = await api<Status>("rate", { rate: n });
            if (saved.rate !== n) throw Error(t("保存失败", "Save failed"));
          } else localStorage.setItem("preview-rate", value);
          set((prev) => ({ ...prev, rate: n }));
          fail("");
        } catch (e) {
          fail(String(e));
        }
      });
    }, delay);
  }
  function choose(src: string) {
    fail("");
    if (offline) {
      if (off.mode === 2 || (isClock(src) && off.mode === 1)) return;
      setFiles(
        files.map((s, i) =>
          i === off.mode ? (isClock(src) ? "clock" : src) : s,
        ),
      );
    } else {
      config({ ...cfg, source: src, overlay: 0 });
      if (tab === "prefs") setTab("display");
    }
  }
  async function add() {
    try {
      const path = await pick();
      if (!path) return;
      setAssets((a) =>
        a.some((i) => i.source === path)
          ? a
          : [{ source: path, name: leaf(path), thumb: null, group: 4 }, ...a],
      );
      choose(path);
      showGrid(false);
      setGroup(0);
      search("");
    } catch (e) {
      fail(String(e));
    }
  }
  const light = (patch: Partial<Light>) =>
    act("light", { light: { ...state.light, ...patch } });
  const tabs = [
    ["display", SlidersHorizontal, t("画面", "Display")],
    ["service", Power, t("服务", "Service")],
    ["offline", Moon, t("脱机", "Offline")],
    ["prefs", Settings2, t("设置", "Settings")],
  ] as const;
  const items = assets.filter(
    (a) =>
      (!group || group === a.group) &&
      name(a).toLowerCase().includes(filter.trim().toLowerCase()),
  );
  const reduceMotion = useReducedMotion();
  const needsSync =
    installed &&
    !!state.engineVersion &&
    state.engineVersion !== state.serviceVersion;
  const running = active || state.background;
  const [grid, showGrid] = useState(false);
  const rail = useRef<HTMLDivElement>(null);
  const browse = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (!grid) return;
    const close = (event: KeyboardEvent) => {
      if (event.key === "Escape") showGrid(false);
    };
    document.addEventListener("keydown", close);
    const button = browse.current;
    return () => {
      document.removeEventListener("keydown", close);
      button?.focus({ preventScroll: true });
    };
  }, [grid]);
  useEffect(() => {
    rail.current?.parentElement?.scrollTo(0, 0);
  }, [group, filter]);
  useEffect(() => {
    rail.current
      ?.querySelector("[aria-pressed=true]")
      ?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [grid, source, assets]);
  const side = (
    <aside className="expanded">
      <div className="library">
        <h2>
          <Layers />
          {t("素材库", "Library")}
        </h2>
        <button
          autoFocus
          className="expand"
          onClick={() => showGrid(!grid)}
          aria-expanded={grid}
          aria-label={t("收起素材库", "Close library")}
        >
          <X />
        </button>
        <Button
          size="icon"
          variant="ghost"
          disabled={!native}
          title={t("导入素材", "Import media")}
          aria-label={t("导入素材", "Import media")}
          onClick={add}
        >
          <Plus />
        </Button>
      </div>
      <label className="search">
        <Search />
        <input
          type="search"
          value={filter}
          onChange={(e) => search(e.target.value)}
          aria-label={t("搜索素材", "Search media")}
          placeholder={t("搜索素材", "Search media")}
        />
      </label>
      <div className="groups">
        {[
          t("全部", "All"),
          t("内置", "Built-in"),
          t("新版", "New"),
          t("旧版", "Classic"),
        ].map(
          (n, i) =>
            (!i || assets.some((a) => a.group === i)) && (
              <button
                key={i}
                aria-pressed={group === i}
                onClick={() => setGroup(i)}
              >
                {n}
              </button>
            ),
        )}
      </div>
      <div ref={rail} className="tiles">
        {items.map((a) => (
          <button
            key={a.source}
            title={name(a)}
            disabled={
              offline &&
              (off.mode === 2 || (off.mode === 1 && isClock(a.source)))
            }
            onClick={() => {
              choose(a.source);
              showGrid(false);
            }}
            aria-pressed={a.source === source && (!offline || !isClock(source))}
          >
            <div className="thumb">
              {a.thumb ? (
                <img loading="lazy" src={a.thumb} alt="" />
              ) : isClock(a.source) ? (
                <Dial lime={a.source === "lime"} lang={lang} rate={0} />
              ) : (
                <FileVideo />
              )}
            </div>
            <span>{name(a)}</span>
          </button>
        ))}
        {!items.length && <p>{t("没有匹配的素材", "No matches")}</p>}
      </div>
    </aside>
  );
  return (
    <div className="shell" data-page={tab}>
      <header>
        <div className="brand">
          <Aperture aria-hidden />
          LumaArc <small>LX800</small>
        </div>
        <nav>
          {tabs.map(([id, Icon, title]) => (
            <button
              key={id}
              aria-current={tab === id ? "page" : undefined}
              onClick={() => {
                setTab(id);
                showGrid(false);
              }}
            >
              {tab === id && (
                <motion.i layoutId="tab" transition={{ duration: 0.17 }} />
              )}
              <Icon />
              <span>{title}</span>
              {id === "prefs" && prefs.updateAvailable && <b />}
            </button>
          ))}
        </nav>
        {needsSync && !busy ? (
          <button className="status" onClick={() => setTab("service")}>
            {t("服务待更新", "Update service")}
          </button>
        ) : (
          <div className="status" role="status">
            <i className={running ? "green" : ""} />
            {busy
              ? t("处理中", "Working")
              : active
                ? t("服务运行中", "Service active")
                : state.background
                  ? t("后台播放中", "Playing")
                  : t("本地预览", "Preview")}
          </div>
        )}
      </header>
      {tab === "prefs" ? (
        <main className="settings">
          <h1>{t("偏好设置", "Preferences")}</h1>
          <Preferences prefs={prefs} />
        </main>
      ) : (
        <main className="workspace">
          <section className="stage" inert={grid}>
            <div className="chassis">
              <div className="socket" />
              <div className="bezel">
                <div className="face">
                  {clock ? (
                    <Dial
                      lime={source === "lime"}
                      lang={lang}
                      rate={state.rate}
                    />
                  ) : img || selected?.thumb ? (
                    <img src={img || selected?.thumb || ""} alt={label} />
                  ) : offline && off.mode === 2 ? null : (
                    <Picture size={38} />
                  )}
                </div>
              </div>
            </div>
            <div className="caption">
              <small>TCOMAS &nbsp; / &nbsp; LX800</small>
              <h1>{label}</h1>
              <span>
                {clock ? (
                  <>
                    <Activity />
                    {state.rate} Hz
                  </>
                ) : offline ? (
                  t("脱机预览", "Offline preview")
                ) : (
                  t("首帧预览", "First frame")
                )}
              </span>
              <div className="spec">480 × 480 px</div>
              <button
                ref={browse}
                className="browse"
                onClick={() => showGrid(true)}
                aria-label={t(
                  "切换表盘，展开素材库",
                  "Browse faces, expand library",
                )}
              >
                <LayoutGrid />
                {t("切换表盘", "Browse faces")}
                <ChevronRight />
              </button>
            </div>
          </section>
          {grid && side}
          <motion.section
            key={tab}
            className="inspector"
            inert={grid}
            initial={reduceMotion ? false : { opacity: 0, y: 4 }}
            animate={{ opacity: 1, y: 0 }}
            transition={{ duration: 0.15 }}
          >
            {tab === "display" && (
              <>
                <div className="timing">
                  {clock ? (
                    <div className="monitor">
                      <label htmlFor="rate">
                        CPU / RAM {t("刷新率", "refresh rate")}
                      </label>
                      <div className="number">
                        <input
                          id="rate"
                          type="number"
                          inputMode="numeric"
                          min={1}
                          max={30}
                          step={1}
                          value={draft}
                          onChange={(e) => rate(e.target.value)}
                          onBlur={() => {
                            if (timer.current) rate(draft, 0);
                          }}
                          onKeyDown={(e) => {
                            if (e.key === "Enter") e.currentTarget.blur();
                          }}
                          onFocus={(e) => e.target.select()}
                          aria-invalid={!valid}
                          aria-describedby="limits"
                        />
                        <span>Hz</span>
                      </div>
                      <p id="limits" className={valid ? "" : "problem"}>
                        {valid
                          ? installed
                            ? t("1–30 Hz · 自动保存", "1–30 Hz · Auto-save")
                            : t("1–30 Hz · 仅预览", "1–30 Hz · Preview only")
                          : t(
                              "请输入 1 到 30 的整数",
                              "Enter an integer from 1 to 30",
                            )}
                      </p>
                    </div>
                  ) : (
                    <>
                      <Field label={t("视频帧率", "Video FPS")}>
                        <select
                          value={cfg.fps}
                          onChange={(e) =>
                            config({ ...cfg, fps: +e.target.value })
                          }
                        >
                          {[5, 10, 15, 20, 25, 30].map((n) => (
                            <option key={n}>{n}</option>
                          ))}
                        </select>
                      </Field>
                      <Field label={t("数据叠加", "Overlay")}>
                        <select
                          value={cfg.overlay}
                          onChange={(e) =>
                            config({ ...cfg, overlay: +e.target.value })
                          }
                        >
                          {[
                            t("无", "Off"),
                            t("底栏", "Bottom"),
                            t("顶栏", "Top"),
                            t("原厂仪表", "Gauges"),
                            t("更多指标", "More stats"),
                          ].map((n, i) => (
                            <option key={n} value={i}>
                              {n}
                            </option>
                          ))}
                        </select>
                      </Field>
                    </>
                  )}
                </div>
                <div className="rotation">
                  <span>{t("旋转角度", "Rotation")}</span>
                  <div className="groups">
                    {[0, 90, 180, 270].map((rotation) => (
                      <button
                        key={rotation}
                        aria-pressed={cfg.rotation === rotation}
                        onClick={() => config({ ...cfg, rotation })}
                      >
                        {rotation}°
                      </button>
                    ))}
                  </div>
                </div>

                <fieldset disabled={!installed || busy}>
                  <Range
                    label={t("亮度", "Brightness")}
                    value={state.light.level}
                    onChange={(level) => light({ level })}
                  />
                  <Toggle
                    label={t("息屏时调至 25%", "Screen off · 25%")}
                    value={state.light.off}
                    change={(off) => light({ off })}
                  />
                  <Toggle
                    label={t("关机时调至 25%", "Shutdown · 25%")}
                    value={state.light.shutdown}
                    change={(shutdown) => light({ shutdown })}
                  />
                </fieldset>
                <div className="actions">
                  {!installed && (
                    <p>
                      {t(
                        "安装 Windows 服务后可同步实屏",
                        "Install the Windows service to sync the display",
                      )}
                    </p>
                  )}
                  <Button
                    disabled={!hw}
                    onClick={() => act(active ? "install" : "start", cfg)}
                  >
                    <ArrowUpRight />
                    {active
                      ? t("应用到圆屏", "Apply to display")
                      : t("后台播放", "Play in background")}
                  </Button>
                  {state.background && (
                    <Button
                      variant="secondary"
                      disabled={busy}
                      onClick={() => act("stop")}
                    >
                      {t("停止播放", "Stop playback")}
                    </Button>
                  )}
                </div>
              </>
            )}
            {tab === "service" && (
              <>
                <h2>
                  <Power />
                  {t("系统服务", "System service")}
                </h2>
                {installed && state.engineVersion && (
                  <p>
                    {t("播放引擎", "Engine")} {state.engineVersion} ·{" "}
                    {t("服务", "Service")}{" "}
                    {state.serviceVersion || t("旧版", "Legacy")}
                  </p>
                )}
                {needsSync && (
                  <Button disabled={!hw} onClick={() => act("syncService")}>
                    {t("同步服务版本", "Sync service version")}
                  </Button>
                )}
                <p>
                  {t(
                    "关闭窗口后，Windows 服务会继续播放。",
                    "Keep playback running after this window closes.",
                  )}
                </p>
                <Button disabled={!hw} onClick={() => act("install", cfg)}>
                  {t("保存并启动服务", "Save and start service")}
                </Button>
                <Button
                  variant="secondary"
                  disabled={!installed || busy}
                  onClick={() => act(active ? "serviceStop" : "serviceStart")}
                >
                  {active
                    ? t("停止服务", "Stop service")
                    : t("启动服务", "Start service")}
                </Button>
                <hr />
                <button
                  className="row"
                  onClick={() => expand(!expanded)}
                  aria-expanded={expanded}
                >
                  {t("运行记录", "Diagnostics")}
                  <ChevronDown />
                </button>
                {expanded && (
                  <div className="logs">
                    {state.diagnostics.map((s, i) => (
                      <p key={i}>{s}</p>
                    ))}
                  </div>
                )}
                <div className="actions">
                  <Button
                    variant="ghost"
                    className="danger"
                    disabled={!installed || busy}
                    onClick={() => act("uninstall")}
                  >
                    <Trash2 />
                    {t("卸载服务", "Uninstall service")}
                  </Button>
                </div>
              </>
            )}
            {offline && (
              <>
                <h2>
                  <Moon />
                  {t("脱机显示", "Offline display")}
                </h2>
                <div className="groups">
                  {[
                    t("待机图", "Still"),
                    t("开机动画", "Loop"),
                    t("熄屏", "Off"),
                  ].map((s, i) => (
                    <button
                      key={s}
                      aria-pressed={off.mode === i}
                      onClick={() => setOff({ ...off, mode: i })}
                    >
                      {s}
                    </button>
                  ))}
                </div>
                {off.mode !== 2 && (
                  <>
                    <Button
                      variant="secondary"
                      disabled={!native}
                      onClick={add}
                    >
                      <Plus />
                      {t("选择文件", "Choose file")}
                    </Button>
                    {!off.mode && (
                      <>
                        <Button variant="ghost" onClick={() => choose("clock")}>
                          <ArchiveRestore />
                          {t("月亮待机图", "Moon standby")}
                        </Button>
                        <Toggle
                          label={t("显示水温", "Water temperature")}
                          value={off.temp}
                          change={(temp) => setOff({ ...off, temp })}
                        />
                      </>
                    )}
                    <Range
                      label={t("待机亮度", "Standby level")}
                      value={off.level}
                      onChange={(level) => setOff({ ...off, level })}
                    />
                  </>
                )}
                <div className="actions">
                  <Button
                    disabled={!installed || busy}
                    variant="secondary"
                    onClick={() =>
                      act("offline", { offline: off, upload: false })
                    }
                  >
                    {t("只应用设置", "Apply settings only")}
                  </Button>
                  {off.mode !== 2 && (
                    <Button
                      disabled={!installed || busy || !source}
                      onClick={() =>
                        act("offline", {
                          offline: off,
                          upload: true,
                          source,
                          fps: cfg.fps,
                        })
                      }
                    >
                      {off.mode
                        ? t("替换开机动画并校验", "Replace and verify loop")
                        : t("替换待机图并校验", "Replace and verify image")}
                    </Button>
                  )}
                </div>
              </>
            )}
          </motion.section>
        </main>
      )}
      {(error || notice || busy) && (
        <div className="toast" role={error ? "alert" : "status"}>
          {busy ? (
            <LoaderCircle className="animate-spin" />
          ) : error ? (
            <CircleDashed />
          ) : (
            <Check />
          )}
          {error || notice || t("正在处理…", "Working…")}
          {error && (
            <button onClick={() => fail("")} aria-label={t("关闭", "Close")}>
              <X />
            </button>
          )}
        </div>
      )}
    </div>
  );
}
