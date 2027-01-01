import { memo, useEffect, useState } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { Cpu, MemoryStick } from "lucide-react";
type Reading = { cpu: number | null; ram: number | null };
function useReadings(rate: number) {
  const [v, set] = useState<Reading>({ cpu: null, ram: null });
  useEffect(() => {
    let live = true,
      handle: number;
    async function poll() {
      if (!rate || !live || document.hidden || !isTauri()) return;
      const start = performance.now();
      try {
        const next = await invoke<Reading>("metrics");
        if (live)
          set((last) =>
            last.cpu === next.cpu && last.ram === next.ram ? last : next,
          );
      } catch {
        return;
      }
      if (live)
        handle = window.setTimeout(
          poll,
          Math.max(5, 1000 / rate - performance.now() + start),
        );
    }
    function changed() {
      clearTimeout(handle);
      if (!document.hidden) void poll();
    }
    document.addEventListener("visibilitychange", changed);
    void poll();
    return () => {
      live = false;
      clearTimeout(handle);
      document.removeEventListener("visibilitychange", changed);
    };
  }, [rate]);
  return v;
}
const pad = (n: number) => String(n).padStart(2, "0");
const Marks = memo(function Marks({
  lime,
  second,
}: {
  lime: boolean;
  second: number;
}) {
  return (
    <>
      {Array.from({ length: 60 }, (_, i) => (
        <path
          key={i}
          d={"M240 9V" + (i % 5 ? 27 : 41)}
          transform={"rotate(" + i * 6 + " 240 240)"}
          strokeWidth={i % 5 ? 3.5 : 7}
          strokeLinecap="round"
          stroke={lime ? "#bafa00" : i % 5 ? "#909090" : "white"}
        />
      ))}
      <g transform={"rotate(" + second * 6 + " 240 240)"}>
        {lime ? (
          <circle cx="240" cy="10" r="7" fill="#bafa00" />
        ) : (
          <>
            <path
              d="M240 11V39"
              stroke="#ff741b"
              strokeWidth="11"
              strokeLinecap="round"
            />
            <circle cx="240" cy="55" r="8" fill="#ff741b" />
            <circle cx="240" cy="55" r="3" fill="#fff1c8" />
          </>
        )}
      </g>
    </>
  );
});
export function Dial({
  lime,
  lang,
  rate,
}: {
  lime: boolean;
  lang: string;
  rate: number;
}) {
  const [now, set] = useState(() => new Date());
  const v = useReadings(rate);
  useEffect(() => {
    if (!rate) return;
    let id: number;
    function tick() {
      set(new Date());
      id = window.setTimeout(tick, 1000 - (Date.now() % 1000) + 5);
    }
    tick();
    return () => clearTimeout(id);
  }, [rate]);
  const h = pad(now.getHours()),
    m = pad(now.getMinutes());
  const day = now
      .toLocaleDateString("en-US", { weekday: "short" })
      .toUpperCase(),
    md =
      pad(now.getDate()) +
      " " +
      now.toLocaleDateString("en-US", { month: "short" }).toUpperCase();
  const date =
    lang === "zh"
      ? "周" +
        "日一二三四五六"[now.getDay()] +
        " · " +
        (now.getMonth() + 1) +
        "月" +
        now.getDate() +
        "日"
      : day + " · " + md;
  const cpu = rate ? (v.cpu ?? "–") : 21,
    ram = rate ? (v.ram ?? "–") : 50;
  return (
    <svg
      viewBox="0 0 480 480"
      className="dial"
      role="img"
      aria-label={h + ":" + m + " CPU " + cpu + "% RAM " + ram + "%"}
      fill="white"
      textAnchor="middle"
      fontWeight={600}
    >
      <Marks lime={lime} second={now.getSeconds()} />
      {lime ? (
        <g fill="#bafa00" fontWeight={950}>
          <text
            x="155"
            y="244"
            fontSize="187"
            textLength="191"
            lengthAdjust="spacingAndGlyphs"
            fill="white"
          >
            {h}
          </text>
          <text
            x="170"
            y="394"
            fontSize="184"
            textLength="166"
            lengthAdjust="spacingAndGlyphs"
          >
            {m}
          </text>
          <text
            x="351"
            y="181"
            fontSize="27"
            textLength="155"
            lengthAdjust="spacingAndGlyphs"
          >
            {day} {md}
          </text>
          {[cpu, ram].map((n, i) => (
            <g key={i} fontSize="44">
              <text
                x="314"
                y={242 + i * 50}
                fill="white"
                textLength="78"
                lengthAdjust="spacingAndGlyphs"
              >
                {i ? "RAM" : "CPU"}
              </text>
              <text
                x="402"
                y={242 + i * 50}
                textLength="73"
                lengthAdjust="spacingAndGlyphs"
              >
                {n}%
              </text>
            </g>
          ))}
        </g>
      ) : (
        <>
          <text x="240" y="109" fontSize="24" fontWeight={500} fill="#e4e4e4">
            {date}
          </text>
          <text x="240" y="146" fontSize="33">
            {h}:{m}
          </text>
          {[cpu, ram].map((n, i) => {
            const color = i ? "#58f997" : "#00aaff",
              Icon = i ? MemoryStick : Cpu;
            return (
              <g key={i} transform={"translate(" + (156 + i * 168) + " 0)"}>
                <Icon
                  x="-59"
                  y="161"
                  width="33"
                  height="33"
                  color={color}
                  fill="none"
                />
                <text x="19" y="191" fontSize="36" fontWeight={700}>
                  {i ? "RAM" : "CPU"}
                </text>
                <text
                  y="275"
                  fontSize={n === 100 ? 74 : 86}
                  fontWeight={900}
                  letterSpacing="-3"
                >
                  {n}
                  <tspan fontSize="52" dy="-11">
                    %
                  </tspan>
                </text>
                <g strokeWidth="11" strokeLinecap="round">
                  <path d="M-63 302H63" stroke="#343434" />
                  {Number(n) > 0 && (
                    <path d={"M-63 302h" + Number(n) * 1.26} stroke={color} />
                  )}
                </g>
              </g>
            );
          })}
        </>
      )}
    </svg>
  );
}
