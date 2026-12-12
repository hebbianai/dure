#!/usr/bin/env node
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { readFile } from "node:fs/promises";
import { resolve } from "node:path";
import { startBrowserViewerChannel } from "./lib/browser-viewer-channel.mjs";

const [installationPath, fixturesPath, waitMinutes = "120"] = process.argv.slice(2);
assert.ok(installationPath && fixturesPath && /^\d{1,4}$/.test(waitMinutes),
  "usage: browser-media-panel-smoke.mjs <pinned-installation.json> <media-fixtures-directory> [wait-minutes]");
assert.equal(process.platform, "darwin");
const installation = JSON.parse(await readFile(installationPath, "utf8"));
for (const key of ["engineExecutable", "chromiumExecutable"])
  assert.equal(typeof installation[key], "string");
const channel = await startBrowserViewerChannel();
try {
  const child = spawn("node", ["scripts/run-with-build-storage.mjs", "--wait-minutes", waitMinutes,
    "qa", "--", "sh", "scripts/qa/lib/tauri-app-runner.sh"], {
    stdio: "inherit",
    env: {
      ...process.env,
      DURE_BROWSER_MEDIA_ENGINE: installation.engineExecutable,
      DURE_BROWSER_MEDIA_CHROMIUM: installation.chromiumExecutable,
      DURE_BROWSER_MEDIA_FIXTURES: resolve(fixturesPath),
      DURE_QA_CLIENT: resolve("scripts/qa/browser-media-panel-client.mjs"),
      DURE_QA_NAME: "native Browser media notice",
      DURE_QA_ARTIFACT_NAME: "browser-media-panel",
      DURE_QA_LAYER: "background",
      DURE_QA_UNIQUE_APP_CHANNEL: "1",
      DURE_QA_WINDOW_URL: "index.html?qaWindowSmokeController=1&qaBrowserPanel=1",
      DURE_QA_WINDOW_PLAN_JSON: JSON.stringify([{
        label: "main", title: "Dure Browser Media QA",
        url: "index.html?qaWindowSmokeController=1&qaBrowserPanel=1",
        width: 1100, height: 900, x: -4000, y: -2000,
        visible: true, focus: false, focusable: false,
      }]),
      VITE_DURE_BROWSER_QA_CHANNEL: channel.url,
      VITE_DURE_BROWSER_QA_TOKEN: channel.token,
    },
  });
  process.exitCode = await new Promise((resolve, reject) => {
    child.once("error", reject);
    child.once("exit", (code) => resolve(code ?? 1));
  });
} finally {
  await channel.close();
}
