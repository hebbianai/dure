// Run with node scripts/qa/markdown-svg.mjs after installing Playwright Chromium.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { resolve } from "node:path";
import { chromium } from "@playwright/test";
import { createTauriStandInPlugin } from "../lib/vite-tauri-stand-in.mjs";
import { startFixtureViteServer } from "./lib/fixture-vite-server.mjs";

const root = resolve(import.meta.dirname, "../..");
const config = JSON.parse(await readFile(resolve(root, "src-tauri/tauri.conf.json"), "utf8"));
assert.ok(config.app.security.csp["img-src"].includes("data:"));
const entry = "scripts/qa/markdown-svg.fixture.html";
const change = "document.getElementById('mark').setAttribute('fill','red')";
const host = "https://diagram.invalid";
const probe = `<svg xmlns="http://www.w3.org/2000/svg" width="160" height="80" onload="${change}">
  <style>@import url("${host}/style.css");</style>
  <image href="${host}/outside.png" width="20" height="20"/>
  <a href="${host}/link"><rect id="mark" width="160" height="80" fill="blue"/></a>
  <script>${change}</script>
  <foreignObject width="30" height="30">
    <div xmlns="http://www.w3.org/1999/xhtml">
      <img src="${host}/nested.png" onerror="${change}"/>
      <script>${change}</script>
    </div>
  </foreignObject>
</svg>`;

const browser = await chromium.launch();
const { server, origin } = await startFixtureViteServer({
  root, entries: [entry], plugins: [createTauriStandInPlugin()],
});
try {
  const page = await browser.newPage();
  await page.emulateMedia({ colorScheme: "dark" });
  await page.goto(`${origin}/${entry}?scene=scheme`, { waitUntil: "networkidle", timeout: 120_000 });
  await page.evaluate(() => document.documentElement.classList.add("dark"));
  const diagram = page.getByRole("img", { name: "Draft to review" });
  await diagram.evaluate((img) => img.decode());
  await page.screenshot({ path: resolve(root, "output/playwright/markdown-svg-scheme-dark.png") });
  assert.equal(await diagram.evaluate((img) => getComputedStyle(img).colorScheme), "light");

  const attempts = [];
  await page.context().route(`${host}/**`, (route) => {
    attempts.push(route.request().url());
    return route.abort();
  });
  const query = new URLSearchParams({ scene: "probe", svg: probe });
  const url = `${origin}/${entry}?${query}`;
  await page.goto(url, { waitUntil: "networkidle", timeout: 120_000 });
  const viewer = page.locator(".prose-terminal");
  await viewer.waitFor();
  const image = viewer.locator("img");
  assert.equal(await image.count(), 1);
  assert.equal(await viewer.locator("pre").textContent(), probe + "\n");
  assert.equal(await viewer.locator("script, foreignObject, a, iframe, #mark").count(), 0);
  assert.deepEqual(attempts, []);

  // Exercise the browser's image boundary with the same URL scheme, even
  // without the app's CSP or its check for missing dependencies.
  const prefix = await image.evaluate(async (img) => {
    await img.decode();
    return img.src.slice(0, img.src.indexOf(",") + 1);
  });
  assert.equal(page.url(), url);
  await page.goto("about:blank");
  const pixel = await page.evaluate(async (src) => {
    const img = new Image();
    document.body.append(img);
    img.src = src;
    await img.decode();
    const context = document.createElement("canvas").getContext("2d");
    context.drawImage(img, 0, 0);
    return [...context.getImageData(80, 40, 1, 1).data];
  }, prefix + encodeURIComponent(probe));
  assert.deepEqual(pixel, [0, 0, 255, 255], "script or event handler changed the blue rectangle");
  await page.locator("img").click();
  await page.waitForLoadState("networkidle");
  assert.equal(page.url(), "about:blank");
  assert.equal(page.context().pages().length, 1);
  assert.deepEqual(attempts, []);
  console.log(`Chromium ${browser.version()}: blue marker unchanged, no external requests or navigation`);
} finally {
  await browser.close();
  await server.close();
}
