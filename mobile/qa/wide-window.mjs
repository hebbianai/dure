// Headless, disposable browser evidence. Uses the existing design fixture server
// and demo transport; never starts a native app or connects to a user's Host.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdir, mkdtemp, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { chromium, webkit, expect } from "@playwright/test";

const mobile = fileURLToPath(new URL("..", import.meta.url));
const output = process.env.DURE_WIDE_QA_OUTPUT ?? await mkdtemp(join(tmpdir(), "dure-wide-qa-"));
for (const directory of ["home", "dure", "discovery", "artifacts"]) await mkdir(join(output, directory), { recursive: true });
const env = { ...process.env, HOME: join(output, "home"), DURE_HOME: join(output, "dure"),
  HMUX_DISCOVERY_ROOT: join(output, "discovery"), VITE_DURE_DEMO: "1", NO_COLOR: "1" };
const server = spawn(process.execPath, [join(mobile, "node_modules/vite/bin/vite.js"),
  "--config", "qa/vite.config.ts", "--host", "127.0.0.1", "--port", "0"],
{ cwd: mobile, env, stdio: ["ignore", "pipe", "pipe"] });
let log = "";
server.stderr.on("data", data => { log += data; });
const ready = new Promise((resolve, reject) => {
  const timer = setTimeout(() => reject(new Error(`Fixture server did not start: ${log}`)), 30_000);
  server.once("error", error => { clearTimeout(timer); reject(error); });
  server.once("exit", code => { clearTimeout(timer); reject(new Error(`Fixture server exited ${code}: ${log}`)); });
  server.stdout.on("data", data => {
    log += data;
    const url = /Local:\s+(http:\/\/127\.0\.0\.1:\d+\/)/.exec(log)?.[1];
    if (url) { clearTimeout(timer); resolve(url); }
  });
});

try {
  const url = await ready;
  for (const [name, browserType] of Object.entries({ chromium, webkit })) {
    const browser = await browserType.launch({ headless: true, env });
    let page;
    try {
      page = await browser.newPage({ viewport: { width: 1024, height: 900 }, locale: "en-US", reducedMotion: "reduce" });
      const errors = [];
      page.on("pageerror", error => errors.push(error.message));
      const shot = label => page.screenshot({ path: join(output, "artifacts", `${name}-${label}.png`) });
      const evidence = () => page.evaluate(() => window.wideQA);
      const sidebar = page.locator(".workspace__list");
      const terminal = page.locator(".session:not(.workspace__behind) .session__terminal");
      const box = page.locator(".session:not(.workspace__behind) .tray__box");
      const listBack = page.locator(".workspace__detail .session:not(.workspace__behind) .list-back");
      const back = page.locator(".scm .session__header .icon-tap").first();
      const assertCenteredHeading = async width => {
        await expect.poll(async () => page.evaluate(expected => {
          const detail = document.querySelector(".workspace__detail")?.getBoundingClientRect();
          const heading = document.querySelector(".workspace__detail .session:not(.workspace__behind) .session__heading")?.getBoundingClientRect();
          if (!detail || !heading || Math.round(detail.width) !== expected - 320) return false;
          return Math.abs((heading.left + heading.right) / 2 - (detail.left + detail.right) / 2) <= 1;
        }, width)).toBe(true);
      };
      await page.goto(`${url}wide.html`);
      await expect(sidebar.getByRole("button", { name: "Search", exact: true })).toBeVisible();
      await expect(sidebar.getByRole("button", { name: "HebbianIDE", exact: true })).toBeVisible();
      await expect(sidebar.locator('[data-needs-you="s-pay-retry"]')).toBeVisible();
      await expect(sidebar.getByRole("button", { name: "New", exact: true })).toBeVisible();
      await expect(page.getByRole("heading", { name: "Select a session" })).toBeVisible();
      await expect.poll(async () => (await sidebar.boundingBox())?.width).toBe(320);
      await shot("empty-wide");
      console.log(`${name}: empty/list layout verified`);

      await page.locator('[data-session-id="s-term"]').click();
      await expect(terminal.locator(".terminal-viewport-row").first()).toBeVisible();
      await expect(page.locator(".session__back")).toBeHidden();
      await expect(page.locator('[data-session-id="s-term"]')).toHaveAttribute("aria-current", "true");
      const node = await terminal.elementHandle();
      const field = await box.elementHandle();
      await terminal.click({ position: { x: 100, y: 80 } });
      await expect(box).toBeFocused();
      // Hardware typing uses the real textarea -> protocol -> synthetic Host.
      for (let line = 0; line < 35; line++) {
        await page.keyboard.insertText(`echo scrollback-${line}`);
        await page.keyboard.press("Enter");
      }
      await page.keyboard.insertText("echo preserved-draft");
      const draft = await box.inputValue();
      const sizes = [[839, 900], [840, 900], [932, 430], [390, 844], [1180, 820], [820, 1180], [1366, 1024], [1024, 768]];
      for (const [width, height] of sizes) {
        await page.setViewportSize({ width, height });
        await expect.poll(async () => (await evidence()).resizes.at(-1)?.columns).toBeGreaterThan(8);
        assert.equal(await terminal.evaluate((current, saved) => current === saved, node), true);
        assert.equal(await box.evaluate((current, saved) => current === saved, field), true);
        await expect(box).toBeFocused();
        assert.equal(await box.inputValue(), draft);
        assert.equal((await evidence()).attachments.length, 1);
        assert.equal((await evidence()).detaches.length, 0);
        const rect = await page.locator(".session:not(.workspace__behind)").boundingBox();
        assert.equal(rect.x, width >= 840 ? 320 : 0);
        assert.equal(Math.round(rect.width), width >= 840 ? width - 320 : width);
        if (width < 840) {
          await expect(sidebar).toBeHidden();
          await expect(listBack).toHaveCount(1);
          await expect(listBack).toBeVisible();
        } else {
          await expect(sidebar).toBeVisible();
          await expect(listBack).toHaveCount(1);
          await expect(listBack).toBeHidden();
        }
        assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true);
      }
      const resizeColumns = (await evidence()).resizes.map(item => item.columns);
      assert.ok(new Set(resizeColumns).size > 3, "Terminal grid must refit each column width");
      console.log(`${name}: resize preserves attachment, field, focus and draft`);

      // A refreshed sidebar must not rebuild the textarea while an IME owns it.
      await box.dispatchEvent("compositionstart");
      await page.evaluate(() => { window.wideQA.catalogRevision++; });
      await expect(sidebar.locator('[data-session-id="s-term"]')).toContainText("refreshed 1", { timeout: 10_000 });
      assert.equal(await box.evaluate((current, saved) => current === saved, field), true);
      await expect(box).toBeFocused();
      await box.dispatchEvent("compositionend");
      await page.keyboard.press("Enter");
      await expect(terminal).toContainText("preserved-draft");
      await page.keyboard.press("ArrowUp");
      await page.keyboard.press("Control+c");
      assert.ok((await evidence()).inputs.some(input => input.key === "ArrowUp"));

      // Mobile history uses finger gestures. Exercise that production path
      // with synthetic touches; desktop wheel input only scrolls the DOM.
      await terminal.evaluate(host => {
        for (const [type, clientY] of [["touchstart", 150], ["touchmove", 500], ["touchend", 500]]) {
          const event = new Event(type, { bubbles: true, cancelable: true });
          Object.defineProperty(event, "touches", { value: [{ identifier: 1, clientX: 450, clientY }] });
          host.dispatchEvent(event);
        }
      });
      await expect.poll(async () => (await evidence()).frames.at(-1)?.followTail).toBe(false);
      for (const width of [390, 1180, 840, 1024]) {
        await page.setViewportSize({ width, height: 700 });
        await expect.poll(async () => (await evidence()).frames.at(-1)?.followTail).toBe(false);
        assert.equal(await terminal.evaluate((current, saved) => current === saved, node), true);
      }
      await shot("terminal-wide");
      console.log(`${name}: census, hardware keys and scrollback verified`);
      await page.setViewportSize({ width: 390, height: 844 });
      await expect(page.locator(".session__back")).toBeVisible();
      await shot("terminal-narrow");
      await page.setViewportSize({ width: 1024, height: 900 });

      // Git is the detail route; the current attachment is kept underneath it,
      // and Back stays visible because it returns to the session, not the list.
      await page.locator(".session__icon--connection").click();
      await expect(page.locator(".scm__file-open").first()).toBeVisible();
      await expect(back).toBeVisible();
      assert.equal((await page.locator(".scm").boundingBox()).x, 320);
      await page.locator(".scm__file-open").first().click();
      await expect(page.locator(".diff__body, .diff__lines, .diff__line").first()).toBeVisible();
      await expect(back).toBeVisible();
      await shot("diff-wide");
      await page.setViewportSize({ width: 390, height: 844 });
      await expect(sidebar).toBeHidden();
      await page.setViewportSize({ width: 1024, height: 900 });
      await back.click();
      await back.click();
      assert.equal(await terminal.evaluate((current, saved) => current === saved, node), true);
      assert.equal((await evidence()).attachments.length, 1);
      assert.equal((await evidence()).detaches.length, 0);

      await page.locator(".session__icon--connection").click();
      await page.locator('.scm__file input[type="checkbox"]').first().check();
      await page.locator(".prform__footer button").click();
      await page.locator(".prform__textarea").fill("QA commit draft");
      await expect(sidebar).toHaveJSProperty("inert", true);
      const sheet = await page.locator(".sheet").boundingBox();
      assert.equal(sheet.x, 320);
      await page.setViewportSize({ width: 390, height: 844 });
      await expect(page.locator(".prform__textarea")).toHaveValue("QA commit draft");
      await page.setViewportSize({ width: 1024, height: 900 });
      await shot("commit-sheet-wide");
      await page.getByRole("button", { name: "Cancel", exact: true }).click();
      await expect(sidebar).toHaveJSProperty("inert", false);

      // Agent chat and Work conversation also hide Back at wide widths and keep
      // their headings centered, while restoring Back below 840px.
      await sidebar.locator('[data-session-id="s-chat"]').click();
      await expect(page.locator(".agent-chat .chat__row").first()).toBeVisible();
      await expect(page.locator(".scm")).toHaveCount(0);
      for (const [width, height] of [[1024, 768], [932, 430]]) {
        await page.setViewportSize({ width, height });
        await expect(listBack).toHaveCount(1);
        await expect(listBack).toBeHidden();
        await assertCenteredHeading(width);
      }
      await page.setViewportSize({ width: 390, height: 844 });
      await expect(listBack).toBeVisible();
      await page.setViewportSize({ width: 1024, height: 900 });

      await sidebar.locator('[data-session-id="s-mobile-folder"]').click();
      await expect(page.locator(".talk .chat__row").first()).toBeVisible();
      for (const [width, height] of [[1024, 768], [932, 430]]) {
        await page.setViewportSize({ width, height });
        await expect(listBack).toHaveCount(1);
        await expect(listBack).toBeHidden();
        await assertCenteredHeading(width);
      }
      await page.setViewportSize({ width: 390, height: 844 });
      await expect(listBack).toBeVisible();
      await page.setViewportSize({ width: 1024, height: 900 });

      // A terminal opened from a Work conversation keeps Back because it returns
      // to that conversation rather than the Work list.
      await page.getByRole("button", { name: "Show its work", exact: true }).click();
      await expect(terminal.locator(".terminal-viewport-row").first()).toBeVisible();
      await expect.poll(async () => (await evidence()).attachments.length).toBe(2);
      await expect(page.locator(".session__back")).toBeVisible();
      await page.locator(".session__back").click();
      await expect(page.locator(".talk .chat__row").first()).toBeVisible();
      await expect(listBack).toHaveCount(1);
      await expect(listBack).toBeHidden();

      // An explicit new selection replaces the detail and attaches exactly once.
      await sidebar.locator('[data-needs-you="s-pay-retry"]').getByRole("button", { name: "Open the terminal", exact: true }).click();
      await expect(terminal.locator(".terminal-viewport-row").first()).toBeVisible();
      await expect.poll(async () => (await evidence()).attachments.length).toBe(3);
      await expect(listBack).toHaveCount(1);
      await expect(listBack).toBeHidden();
      // Filtering the Work list keeps the open terminal attached.
      await sidebar.getByRole("button", { name: "Search", exact: true }).click();
      const workingScope = sidebar.getByRole("toolbar").getByRole("button", { name: /^Working/ });
      await workingScope.click();
      await expect(workingScope).toHaveAttribute("aria-pressed", "true");
      await expect(terminal).toBeVisible();
      assert.equal((await evidence()).attachments.length, 3);
      // Returning to phone navigation is still Back -> current Work list.
      await page.setViewportSize({ width: 390, height: 844 });
      await expect(listBack).toBeVisible();
      await listBack.click();
      await expect(page.locator(".session:not(.workspace__behind)")).toHaveCount(0);
      await expect(sidebar).toBeVisible();
      await expect(workingScope).toHaveAttribute("aria-pressed", "true");
      await shot("home-narrow");
      await page.setViewportSize({ width: 1024, height: 900 });
      await expect(page.getByRole("heading", { name: "Select a session" })).toBeVisible();
      await expect(page.locator(".workspace__behind")).toBeHidden();
      assert.deepEqual(errors, []);
      await writeFile(join(output, "artifacts", `${name}-evidence.json`), JSON.stringify(await evidence(), null, 2));
      console.log(`${name}: PASS — resize, attachment/draft/scrollback, hardware keys, census, Git/diff/sheet, Back visibility, navigation`);
    } catch (error) {
      if (page) {
        await page.screenshot({ path: join(output, "artifacts", `${name}-failure.png`) });
        await writeFile(join(output, "artifacts", `${name}-failure.json`), JSON.stringify(await page.evaluate(() => window.wideQA), null, 2));
      }
      throw error;
    } finally { await browser.close(); }
  }
} finally {
  server.kill("SIGTERM");
  await writeFile(join(output, "artifacts", "vite.log"), log);
  console.log(`Evidence: ${output}`);
}
