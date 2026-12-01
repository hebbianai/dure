import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import {
  closeSync,
  copyFileSync,
  fsyncSync,
  mkdirSync,
  openSync,
  readFileSync,
  renameSync,
  writeFileSync,
  writeSync,
} from "node:fs";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { appWindowId, captureAppWindow } from "./lib/app-window-capture.mjs";
import { waitForQaLogReceipt } from "./lib/qa-log-receipt.mjs";

const proof = process.env.DURE_QA_BACKEND_RELEASE_CHIP_PROOF;
const evidence = process.env.DURE_QA_EVIDENCE_DIR;
const stateRoot = process.env.DURE_QA_STATE_ROOT;
const home = process.env.HOME;
const dureHome = process.env.DURE_HOME;
assert.ok(proof && evidence && stateRoot && home && dureHome, "Run through backend-release-chip-smoke.sh");
assert.ok(home.startsWith(`${stateRoot}/`), "QA HOME must stay inside its state root");
assert.ok(dureHome.startsWith(`${stateRoot}/`), "QA DURE_HOME must stay inside its state root");

const CAPABILITY = "backend.release.v1";
const STAGES = ["empty", "few", "many", "versions"];
const THEMES = ["light", "dark"];
/** Profiles pinned to a backend from before the release report. */
const OLDER = {
  empty: [],
  few: ["build-vm"],
  many: ["build-vm", "gpu-box", "staging", "ci-runner"],
  versions: [],
};
const catalogPath = join(dureHome, "backend-profiles.json");

function receipt(phase, timeoutMs = 240_000) {
  return waitForQaLogReceipt(`backend-release-chip-${phase}`, proof, {
    timeoutMs, failedName: "backend-release-chip-failed",
  });
}

/** Copies of the managed local profile under `ids`, each without the release
 * capability, written the way the CLI replaces the owner-only catalog. */
function pinOlderProfiles(ids) {
  const catalog = JSON.parse(readFileSync(catalogPath, "utf8"));
  const local = catalog.profiles.find((profile) => profile.id === "local");
  assert.ok(local?.expected.capabilities.includes(CAPABILITY), "the local backend does not declare the release report");
  const older = new Set(Object.values(OLDER).flat());
  catalog.profiles = [
    ...catalog.profiles.filter((profile) => !older.has(profile.id)),
    ...ids.map((id) => ({
      ...local,
      id,
      default: false,
      expected: {
        ...local.expected,
        capabilities: local.expected.capabilities.filter((capability) => capability !== CAPABILITY),
      },
    })),
  ];
  const temporary = join(dureHome, `.backend-profiles-${randomUUID()}.tmp`);
  const descriptor = openSync(temporary, "wx", 0o600);
  try {
    writeSync(descriptor, `${JSON.stringify(catalog, null, 2)}\n`);
    fsyncSync(descriptor);
  } finally {
    closeSync(descriptor);
  }
  renameSync(temporary, catalogPath);
}

function verify(phase, facts, started) {
  const [stage, theme] = phase.split("-");
  const app = started.appVersion;
  assert.equal(facts.dark, theme === "dark", `${phase}: wrong theme`);
  if (stage === "empty") {
    assert.equal(facts.chip, null, `${phase}: the notice shows while every backend matches`);
    return;
  }
  const lines = stage === "versions"
    ? [
        `Backend build-vm runs Dure 0.2.63; this app runs ${app}.`,
        `Backend gpu-box runs Dure 0.2.80; this app runs ${app}.`,
        `Backend staging runs a Dure release older than this app's (${app}).`,
      ]
    : OLDER[stage].map((id) => `Backend ${id} runs a Dure release older than this app's (${app}).`);
  assert.equal(facts.chip?.tag, "BUTTON", `${phase}: the notice does not open the update steps`);
  assert.equal(facts.chip.label, "Backend outdated", `${phase}: wrong label`);
  assert.deepEqual(facts.tooltip, [...lines, "Click for the update steps."], `${phase}: wrong tooltip`);
  assert.equal(facts.chip.name, facts.tooltip.join(" "), `${phase}: the accessible name differs from the tooltip`);
}

const started = await receipt("started", 600_000);
assert.equal(started.local?.state, "reported", `the local backend did not report its release: ${JSON.stringify(started.local)}`);
assert.equal(started.local.version, started.appVersion, "the local backend runs another release than the app");
const windowId = appWindowId();
const images = [];
const reports = {};
const artifacts = process.env.DURE_QA_ARTIFACT_ROOT ?? "artifacts/qa";
const imageDir = join(artifacts, `backend-release-chip-${proof}`);
mkdirSync(imageDir, { recursive: true });
for (const stage of STAGES) {
  pinOlderProfiles(OLDER[stage]);
  writeFileSync(join(home, "backend-release-stage"), stage);
  for (const theme of THEMES) {
    const phase = `${stage}-${theme}`;
    reports[phase] = await receipt(phase);
    // An off-screen WKWebView window composites after the DOM settles.
    await delay(1_000);
    const name = `${phase}.png`;
    captureAppWindow(windowId, join(evidence, name));
    copyFileSync(join(evidence, name), join(imageDir, name));
    images.push(name);
    writeFileSync(join(home, `backend-release-captured-${phase}`), "");
  }
}
await receipt("done");

const failures = [];
for (const [phase, facts] of Object.entries(reports)) {
  try {
    verify(phase, facts, started);
  } catch (error) {
    failures.push(error.message);
  }
}
const report = { result: failures.length === 0 ? "passed" : "failed", failures, images, started, reports };
writeFileSync(join(evidence, "backend-release-chip.json"), JSON.stringify(report, null, 2));
writeFileSync(join(imageDir, "backend-release-chip.json"), JSON.stringify(report, null, 2));
assert.deepEqual(failures, [], JSON.stringify(failures));
console.log("PASS: the title bar names each configured backend on an older Dure release and nothing while they match, in light and dark", { imageDir });
