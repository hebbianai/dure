import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { once } from "node:events";
import { mkdir, readFile, realpath, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { basename, join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { promisify } from "node:util";
import { appWindowId, captureAppWindow } from "./lib/app-window-capture.mjs";
import { browserViewerRequest } from "./lib/browser-viewer-channel.mjs";

const root = await realpath(process.env.DURE_QA_STATE_ROOT);
assert.ok(basename(root).startsWith("dure-browser-media-panel."));
assert.equal(await realpath(process.env.HOME), join(root, "home"));
assert.equal(await realpath(process.env.DURE_HOME), join(root, "home/.dure"));
assert.ok(process.env.HMUX_DISCOVERY_ROOT.startsWith(`${root}/`));
assert.equal(process.env.DURE_QA_LAYER, "background");
const evidence = process.env.DURE_QA_EVIDENCE_DIR;
const cli = join(process.env.HOME, ".local/share/hebbian-ide-cli/channels", process.env.DURE_APP_CHANNEL, "bin/dure");
const execute = promisify(execFile);
const reports = [];
const cases = [];
let revision = 0;
let resourceId;
let outcome;
const notice = "This browser can't play a video format on this page. Try opening the page in your browser.";
const files = new Map(await Promise.all(["h264-aac.mp4", "vp9-opus.webm"].map(async (name) =>
  [name, await readFile(join(process.env.DURE_BROWSER_MEDIA_FIXTURES, name))])));
const server = createServer((request, response) => {
  const url = new URL(request.url, "http://127.0.0.1");
  const name = url.pathname.slice(1);
  if (files.has(name)) {
    response.setHeader("Content-Type", name.endsWith("mp4") ? "video/mp4" : "video/webm");
    response.end(files.get(name));
    return;
  }
  const count = [0, 1, 2, 8].find((value) => String(value) === url.searchParams.get("count")) ?? 0;
  const file = files.has(url.searchParams.get("file")) ? url.searchParams.get("file") : "h264-aac.mp4";
  response.setHeader("Content-Type", "text/html; charset=utf-8");
  response.end(`<!doctype html><meta charset="utf-8"><title>Media gallery</title>
    <style>body{margin:24px;font:16px system-ui;background:#f4f4f5;color:#18181b}main{display:grid;grid-template-columns:repeat(3,1fr);gap:16px}video{width:100%;aspect-ratio:16/9;background:#09090b}h2{font-size:14px;font-weight:500}</style>
    <h1>Media gallery</h1><p>${count ? `${count} videos` : "No videos on this page"}</p><main>
    ${Array.from({ length: count }, (_, index) => `<section><h2>Video ${index + 1}</h2><video controls autoplay muted loop src="/${file}"></video></section>`).join("")}</main>`);
});
server.listen(0, "127.0.0.1");
await once(server, "listening");
async function bounded(label, read, ready) {
  const deadline = Date.now() + 60_000;
  let value;
  while (Date.now() < deadline) {
    value = await read();
    if (ready(value)) return value;
    await delay(100);
  }
  throw new Error(`${label}: ${JSON.stringify(value)}`);
}
async function command(args) {
  const { stdout } = await execute(cli, ["browser", ...args], { timeout: 60_000, maxBuffer: 4 * 1024 * 1024 });
  return JSON.parse(stdout);
}
async function action(action, fields = {}) {
  const current = ++revision;
  await browserViewerRequest("/configuration", { revision: current, action, ...fields });
  const rows = await bounded(action, () => browserViewerRequest("/reports"),
    (rows) => rows.some((row) => row.type === "browser-panel" && row.revision === current));
  const report = rows.find((row) => row.type === "browser-panel" && row.revision === current);
  assert.equal(report.result, "passed", JSON.stringify(report));
  assert.match(report.userAgent, /AppleWebKit/);
  const { frame, selectionTrace, ...summary } = report;
  reports.push({ ...summary, frame: frame && { width: frame.width, height: frame.height } });
  return report;
}
try {
  await delay(20_000); // Let cold Vite dependency reloads settle before attaching.
  await action("backend-ready");
  await mkdir(join(process.env.DURE_HOME, "browser"), { recursive: true, mode: 0o700 });
  await writeFile(join(process.env.DURE_HOME, "browser/installation.json"), JSON.stringify({
    engineExecutable: process.env.DURE_BROWSER_MEDIA_ENGINE,
    chromiumExecutable: process.env.DURE_BROWSER_MEDIA_CHROMIUM,
  }), { mode: 0o600 });
  assert.equal((await command(["runtime", "status"])).result.state, "ready");
  const created = await command(["create"]);
  const resource = created.result.control.resource;
  resourceId = resource.resource_id;
  const pageId = (await command(["show", resourceId])).result.pages[0].page.page_id;
  const lease = (await command(["control", resourceId, "--controller", "media-capture-agent"])).result.controller;
  const flags = ["--page", pageId, "--controller", lease.controller_id, "--epoch", lease.epoch];
  const url = `http://127.0.0.1:${server.address().port}/?count=0`;
  await command(["goto", resourceId, url, ...flags]);
  await action("attach", { resource, pageId, url });
  const windowId = appWindowId();
  for (const theme of ["light", "dark"]) {
    for (const [state, count, file] of [["empty", 0, "h264-aac.mp4"], ["few", 2, "h264-aac.mp4"],
      ["many", 8, "h264-aac.mp4"], ["recovered", 1, "vp9-opus.webm"]]) {
      const url = `http://127.0.0.1:${server.address().port}/?count=${count}&file=${file}`;
      await command(["goto", resourceId, url, ...flags]);
      const failed = count > 0 && file.endsWith("mp4");
      const read = () => command(["eval", resourceId,
        "Array.from(document.querySelectorAll('video'),v=>({error:v.error?.code??null,readyState:v.readyState,time:v.currentTime}))", ...flags]);
      const decoded = await bounded("native media state", read, (value) => {
        const videos = value.result.response.data.result;
        return videos.length === count && videos.every((video) => failed ? video.error === 4 : video.readyState === 4);
      });
      const observed = await bounded("native pane media notice", () => action("observe", { theme }),
        (report) => report.address === url && report.status.includes(notice) === failed);
      assert.equal(observed.status.split(notice).length - 1, failed ? 1 : 0);
      await delay(1000);
      const image = `${state}-${theme}.png`;
      captureAppWindow(windowId, join(evidence, image));
      cases.push({ state, theme, count, image, media: decoded.result.response.data.result, notice: failed });
    }
  }
  await action("close");
  resourceId = undefined;
  outcome = { result: "passed", scope: "actual Browser panel, native Tauri IPC and pinned Chromium; background window" };
} catch (error) {
  outcome = { result: "failed", error: String(error.stack ?? error) };
} finally {
  if (resourceId) await command(["close", resourceId]).catch((error) => { outcome.cleanupError = String(error); });
  server.closeAllConnections();
  await new Promise((resolve) => server.close(resolve));
  await writeFile(join(evidence, "last-status.json"), JSON.stringify({ ...outcome, cases, reports }, null, 2));
}
assert.equal(outcome.result, "passed", JSON.stringify(outcome));
assert.equal(outcome.cleanupError, undefined);
console.log("Native Browser media notice: empty/few/many/recovery in light/dark PASS");
