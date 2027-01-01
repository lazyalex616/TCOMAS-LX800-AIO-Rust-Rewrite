import { readFileSync } from "node:fs";
import { test, expect } from "@playwright/test";
test("immediate rate entry, input validation, focus and layout", async ({
  page,
}) => {
  const thumbs = ["晨曦微澜", "极夜山岚", "流光海岸"].map((name) => ({
    name,
    group: 1,
    source: name,
    thumb:
      "data:image/jpeg;base64," +
      readFileSync("../thumbs/" + name + ".jpg").toString("base64"),
  }));
  await page.addInitScript((images) => {
    const rates: number[] = [];
    Object.assign(window, {
      rates,
      isTauri: true,
      __TAURI_INTERNALS__: {
        invoke: async (cmd: string, args: any) => {
          if (cmd === "metrics") return { cpu: 21, ram: 50 };
          if (cmd === "system_locale") return "zh-CN";
          if (cmd === "panel") {
            const r = args.request;
            if (r.action === "gallery")
              return {
                assets: [
                  ...["clock", "lime"].map((source) => ({
                    source,
                    group: 1,
                  })),
                  ...images,
                ],
              };
            if (r.action === "rate") rates.push(r.rate);
            return {
              service: "running",
              engineVersion: "1.3.1",
              serviceVersion: r.action === "status" ? null : "1.3.1",
              rate: r.rate || 30,
              source: "clock",
              fps: 30,
              overlay: 0,
              rotation: 90,
              light: { level: 90, off: true, shutdown: false },
              offline: { level: 25, mode: 0, temp: false },
              diagnostics: [],
            };
          }
          return null;
        },
      },
    });
  }, thumbs);
  await page.goto("/");
  await page.getByText("服务待更新").click();
  await page.getByText("同步服务版本").click();
  await expect(page.getByText("服务运行中")).toBeVisible();
  await page.locator("nav button").first().click();
  await expect(page.getByRole("slider")).toHaveAttribute("min", "25");
  await page.getByRole("slider").press("Home");
  await expect(page.getByRole("slider")).toHaveValue("25");
  const input = page.getByRole("spinbutton");
  for (const n of ["0", "31", "2.5", ""]) {
    await input.fill(n);
    await expect(input).toHaveAttribute("aria-invalid", "true");
  }
  const events = () => page.evaluate(() => (window as any).rates);
  for (const n of [1, 10, 30]) {
    await input.fill(String(n));
    await expect.poll(events).toContain(n);
  }
  expect(await events()).toEqual([1, 10, 30]);
  for (const [width, height] of [
    [1220, 800],
    [760, 540],
  ]) {
    await page.setViewportSize({ width, height });
    await page.emulateMedia({ colorScheme: width === 760 ? "dark" : "light" });
    await input.blur();
    await page.screenshot({ path: "test-results/" + width + ".png" });
    expect(
      await page.evaluate(() =>
        [...document.querySelectorAll("header,.inspector,.workspace")].every(
          (e) => e.scrollWidth <= e.clientWidth + 1,
        ),
      ),
    ).toBeTruthy();
  }
  await page.getByRole("button", { name: "展开素材库" }).click();
  await expect(page.locator("aside")).toHaveClass(/expanded/);
  await page.screenshot({ path: "test-results/gallery.png" });
  await page.keyboard.press("Escape");
  await expect(page.locator(".browse")).toBeFocused();
  await page.locator(".browse").click();
  await page.locator(".tiles button").nth(1).click();
  await expect(page.locator("aside")).toHaveCount(0);
  await page.getByRole("button", { name: "展开素材库" }).click();
  await expect(page.locator(".tiles button").nth(1)).toHaveAttribute(
    "aria-pressed",
    "true",
  );
  await page.locator(".tiles button").nth(1).click();
  await expect(input).toHaveValue("30");
  const tab = page.locator("nav button").nth(1);
  await tab.click();
  expect(await tab.evaluate((e) => e.matches(":focus-visible"))).toBeFalsy();
  await page.keyboard.press("Tab");
  expect(
    await page
      .locator("nav button")
      .nth(2)
      .evaluate((e) => e.matches(":focus-visible")),
  ).toBeTruthy();
  for (const i of [1, 2, 3]) {
    await page.locator("nav button").nth(i).click();
    if (i === 2)
      await expect(page.getByRole("slider")).toHaveAttribute("min", "25");
    await page.screenshot({ path: "test-results/tab" + i + ".png" });
    expect(
      await page.evaluate(
        () => document.documentElement.scrollWidth <= innerWidth,
      ),
    ).toBeTruthy();
  }
});
test("local preview remembers rate", async ({ page }) => {
  await page.goto("/");
  await page.locator("#rate").fill("13");
  await expect(page.getByText("13 Hz", { exact: true })).toBeVisible();
  await page.reload();
  await expect(page.locator("#rate")).toHaveValue("13");
});
