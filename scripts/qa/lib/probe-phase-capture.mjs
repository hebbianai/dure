import assert from "node:assert/strict";
import { copyFileSync, mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { appWindowId, captureAppWindow } from "./app-window-capture.mjs";
import { waitForQaLogReceipt } from "./qa-log-receipt.mjs";

/**
 * The client half of an in-app probe that shows one surface in phases
 * (`capturePhases` in src/qa/probeSteps.ts): it waits until no newer page load
 * replaced the probe, then captures the app window once for each phase the
 * probe reports, into `evidence` and `imageDir`, and returns the reports.
 */
export async function captureProbePhases({ prefix, proof, phases, home, evidence, imageDir }) {
  const receipt = (phase, timeoutMs = 240_000) =>
    waitForQaLogReceipt(`${prefix}-${phase}`, proof, { timeoutMs, failedName: `${prefix}-failed` });
  // A cold worktree spends minutes in Vite dependency reloads, and each
  // restarts the probe; start with the load that stays.
  let started = await receipt("started", 480_000);
  for (;;) {
    await delay(15_000);
    const latest = await receipt("started");
    if (latest.run === started.run) break;
    started = latest;
  }
  const { run } = started;
  writeFileSync(join(home, `${prefix}-go-${run}`), "");
  const windowId = appWindowId();
  mkdirSync(imageDir, { recursive: true });
  const reports = {};
  const images = [];
  for (const phase of phases) {
    reports[phase] = await receipt(phase);
    assert.equal(reports[phase].run, run, `${phase}: reported by another page load`);
    const name = `${phase}.png`;
    // An off-screen WKWebView window composites after the DOM settles; a
    // theme switch can still be on its way to the window's backing store.
    await delay(1_000);
    captureAppWindow(windowId, join(evidence, name));
    copyFileSync(join(evidence, name), join(imageDir, name));
    images.push(name);
    writeFileSync(join(home, `${prefix}-captured-${run}-${phase}`), "");
  }
  await receipt("done");
  return { reports, images };
}
