import { invoke, isTauri } from "@tauri-apps/api/core";
export type Asset = {
  name: string;
  source: string;
  thumb: string | null;
  group: number;
};
export type Light = { level: number; off: boolean; shutdown: boolean };
export type Offline = { mode: number; level: number; temp: boolean };
export type Config = {
  source: string;
  fps: number;
  rotation: number;
  overlay: number;
};
export type Status = Config & {
  rate: number;
  light: Light;
  offline: Offline;
  service: string;
  engineVersion?: string;
  serviceVersion?: string | null;
  background: boolean;
  diagnostics: string[];
};
export const initial: Status = {
  source: "clock",
  fps: 30,
  rotation: 90,
  overlay: 0,
  light: { level: 100, off: false, shutdown: false },
  offline: { level: 25, mode: 0, temp: false },
  rate: 30,
  service: "unknown",
  background: false,
  diagnostics: [],
};
export const isClock = (s: string) => s === "clock" || s === "lime";
export function panel<T>(action: string, lang: string, payload: object = {}) {
  return invoke<T>("panel", {
    request: { action, lang: lang === "zh" ? "zh-CN" : "en", ...payload },
  });
}
export const native = isTauri();
export const leaf = (path: string) => path.split(/[\\/]/).pop() || path;
export const pick = () => invoke<string | null>("pick_media");
