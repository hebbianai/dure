import fs from "node:fs"; import path from "node:path"; import { spawn, execFileSync } from "node:child_process"; import { createRequire } from "node:module";
const { chromium } = createRequire(path.join(process.env.PROBE_TOOLS, "x.js"))("playwright-core");
const out = process.env.PROBE_OUT; const app = process.env.PROBE_APP;
setTimeout(() => { console.log("driver out of time"); process.exit(3); }, 660_000).unref();
const pause = (ms) => new Promise((r) => setTimeout(r, ms));
let browser, page, n = 0;
async function start() {
  const began = Date.now(); spawn(app, [], { detached: true, stdio: "ignore" }).unref(); browser = undefined;
  for (let i = 0; i < 120 && !browser; i++) { browser = await chromium.connectOverCDP("http://127.0.0.1:9222").catch(() => undefined); if (!browser) await pause(500); }
  if (!browser) throw new Error("no window");
  for (let i = 0; i < 40 && !browser.contexts().flatMap((c) => c.pages()).length; i++) await pause(250);
  page = browser.contexts().flatMap((c) => c.pages())[0]; page.setDefaultTimeout(6000);
  page.on("console", (m) => { if (m.type() === "error") console.log("  console.error", m.text().slice(0, 260)); });
  await page.getByRole("button").first().waitFor({ timeout: 30000 }); console.log("START window with buttons after ms", Date.now() - began);
  await pause(6000);
}
const text = async () => (await page.evaluate(() => document.body.innerText)).replace(/\u00a0/g, " ").replace(/\n{2,}/g, "\n");
const alerts = () => page.evaluate(() => [...document.querySelectorAll('[role="status"],[role="alert"]')].map((e) => e.innerText.trim()).filter(Boolean));
async function report(name) { n++; const f = `${String(n).padStart(2, "0")}-${name}`; await page.screenshot({ path: path.join(out, f + ".png") }).catch((e) => console.log("shot", e.message)); fs.writeFileSync(path.join(out, f + ".html"), await page.content().catch(() => ""));
  console.log(`\n##### ${f}\n${(await text().catch((e) => e.message)).slice(0, 2500)}\n-- alerts ${JSON.stringify(await alerts().catch(() => []))}`); }
const buttons = async () => console.log("BUTTONS", JSON.stringify(await page.evaluate(() => [...document.querySelectorAll('button,[role="tab"],[role="menuitem"],[role="option"],a')].filter((e) => e.offsetParent).map((e) => (e.getAttribute("aria-label") || e.innerText || e.title || "").trim().slice(0, 60)))));
const step = async (name, f) => { try { await f(); } catch (e) { console.log(`STEP FAILED ${name}: ${e.message.split("\n").slice(0, 3).join(" | ")}`); } await report(name).catch(() => {}); };
async function palette(q, option) { await page.keyboard.press("Escape"); await page.keyboard.press("Control+P"); await pause(800); await page.keyboard.type(q, { delay: 15 }); await pause(1500); if (option) await page.getByRole("option", { name: option }).first().click(); }
const term = () => page.locator('[data-testid="structured-terminal-viewport"]').last();
const screen = async () => (await term().innerText().catch(() => "<none>")).replace(/\u00a0/g, " ").trimEnd();
const type = async (t) => { await page.locator("textarea").last().focus(); await page.keyboard.type(t, { delay: 12 }); await page.keyboard.press("Enter"); };
const until = async (re, s) => { for (let i = 0; i < s * 2; i++) { if (re.test(await screen())) return true; await pause(500); } return false; };

await start();
const box = () => page.locator('textarea,[contenteditable="true"]').last();
await step("work-options", async () => { await page.getByRole("button", { name: "Run settings" }).click(); await pause(1500); await buttons(); });
await page.keyboard.press("Escape");
await step("work-send", async () => { await box().click(); await page.keyboard.type("Say hello", { delay: 15 }); await page.getByRole("button", { name: "Send" }).last().click(); await pause(9000); });
await step("use-a-server", async () => { await page.getByRole("button", { name: "New", exact: true }).first().click().catch(() => {}); await page.getByRole("button", { name: "Use a server" }).click(); await pause(2500); await buttons(); });
await page.keyboard.press("Escape");
await step("settings", async () => { await page.getByRole("button", { name: /^Settings/ }).first().click(); await pause(2500); await buttons(); });
for (const tab of ["Accounts", "Agents", "Phone", "Team", "Providers", "General"]) await step("settings-" + tab, async () => { await page.getByRole("button", { name: tab }).or(page.getByRole("tab", { name: tab })).first().click({ timeout: 2500 }); await pause(1800); });
await page.keyboard.press("Escape");
await step("codex", async () => { await palette("Open new terminal", "Open new terminal"); await until(/>\s*$/, 25); await type("cd C:\\work\\demo && codex"); await until(/Sign in|login|ChatGPT|trust/i, 40); await pause(3000); });
const procs = () => execFileSync("tasklist.exe", ["/NH"], { encoding: "utf8" }).split("\n").filter((l) => /dure|hmux|claude|codex/i.test(l)).join("\n");
await browser.close().catch(() => {});
execFileSync("powershell.exe", ["-NoProfile", "-Command", "Get-Process dure | ForEach-Object { $_.CloseMainWindow() }"], { stdio: "inherit" }); await pause(5000);
console.log("PROCESSES before the second install\n" + procs());
const setup = fs.readdirSync(path.join(process.env.RUNNER_TEMP, "installer")).find((f) => f.endsWith("-setup.exe"));
const began = Date.now(); let code = "0"; try { execFileSync(path.join(process.env.RUNNER_TEMP, "installer", setup), ["/S"], { timeout: 90000 }); } catch (e) { code = String(e.status ?? e.code); }
console.log("INSTALL OVER A RUNNING TERMINAL: exit", code, "ms", Date.now() - began, "\n" + procs());
await start().catch((e) => console.log("RESTART FAILED", e.message)); await report("after-second-install"); console.log("screen:", (await screen()).slice(-600));
await browser.close().catch(() => {});
execFileSync("powershell.exe", ["-NoProfile", "-Command", "Get-Process dure | ForEach-Object { $_.CloseMainWindow() }"], { stdio: "inherit" }); process.exit(0);
