import { defineConfig } from "@playwright/test";
export default defineConfig({
  testDir: "tests",
  workers: 1,
  use: {
    baseURL: "http://127.0.0.1:41739",
    locale: "zh-CN",
    reducedMotion: "reduce",
    channel: "msedge",
  },
  webServer: { command: "npm run dev", url: "http://127.0.0.1:41739" },
});
