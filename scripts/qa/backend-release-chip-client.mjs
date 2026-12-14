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
import { createServer } from "node:net";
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

const STAGES = ["empty", "unreachable", "few", "many"];
const THEMES = ["light", "dark"];
const VIEWS = ["titlebar", "settings"];
/** SSH profiles pinned to a closed port for `unreachable`; the second's
 * backend lacks one capability the app asks for. */
const UNREACHABLE = [
  { id: "build-vm", lacks: [] },
  { id: "gpu-box", lacks: ["agent_manager.v1"] },
];
const SSH_IDS = new Set(UNREACHABLE.map(({ id }) => id));
const catalogPath = join(dureHome, "backend-profiles.json");
const referencesPath = join(dureHome, "backend-ssh-references.json");
const materialDirectory = join(dureHome, "backend-ssh");

function receipt(phase, timeoutMs = 240_000) {
  return waitForQaLogReceipt(`backend-release-chip-${phase}`, proof, {
    timeoutMs, failedName: "backend-release-chip-failed",
  });
}

/** Write an owner-only file the way the CLI replaces its state. */
function replaceOwnerFile(path, source) {
  const temporary = `${path}.${randomUUID()}.tmp`;
  const descriptor = openSync(temporary, "wx", 0o600);
  try {
    writeSync(descriptor, source);
    fsyncSync(descriptor);
  } finally {
    closeSync(descriptor);
  }
  renameSync(temporary, path);
}

/** A loopback port nothing listens on. */
async function closedPort() {
  const server = createServer();
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  const { port } = server.address();
  await new Promise((resolve) => server.close(resolve));
  return port;
}

/** The managed local profile, plus for `unreachable` SSH profiles to a closed
 * loopback port with their own known_hosts files, as `dure profiles add`
 * writes them. */
async function pinStage(stage) {
  const catalog = JSON.parse(readFileSync(catalogPath, "utf8"));
  const local = catalog.profiles.find((profile) => profile.id === "local");
  assert.ok(local, "the disposable catalog has no local profile");
  catalog.profiles = catalog.profiles.filter((profile) => !SSH_IDS.has(profile.id));
  if (stage === "unreachable") {
    mkdirSync(materialDirectory, { recursive: true, mode: 0o700 });
    const port = await closedPort();
    const references = [];
    for (const { id, lacks } of UNREACHABLE) {
      const knownHosts = join(materialDirectory, `${id}.known_hosts`);
      replaceOwnerFile(knownHosts, `[127.0.0.1]:${port} ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMzQaQ0b2y6Bp5zZ0bHk1u6ITqVj0yRk6m3dQdJ6hT4p\n`);
      references.push({ reference: `known-hosts-profile:${id}`, kind: "known_hosts_file", path: knownHosts });
      catalog.profiles.push({
        id,
        transport: {
          kind: "ssh",
          host: "127.0.0.1",
          port,
          user: "dure",
          endpoint: { kind: "unix_socket", path: "/home/dure/.dure/backend/control-plane.sock" },
          batchMode: true,
          strictHostKeyChecking: "yes",
          connectTimeoutMs: 1_000,
        },
        auth: { kind: "ssh_agent" },
        trust: { kind: "known_hosts", reference: `known-hosts-profile:${id}` },
        expected: {
          backendId: `${id}-backend`,
          generation: `${id}-generation-1`,
          protocol: local.expected.protocol,
          capabilities: [
            ...local.expected.capabilities.filter((capability) => !lacks.includes(capability)),
            "backend.transport.ssh_gateway",
          ],
        },
        deadlineMs: 5_000,
      });
    }
    replaceOwnerFile(referencesPath, `${JSON.stringify({
      schemaVersion: 1, kind: "dure.backend_ssh_references", references,
    }, null, 2)}\n`);
  }
  replaceOwnerFile(catalogPath, `${JSON.stringify(catalog, null, 2)}\n`);
}

const SEEDED = {
  few: [["build-vm", "Outdated"], ["gpu-box", "Update available"]],
  many: [
    ["build-vm", "Outdated"],
    ["old-box", "Outdated"],
    ["staging", "Can't be reached"],
    ["gpu-box", "Update available"],
    ["lab-mac", "Update available"],
    ["ci-runner", "Up to date"],
  ],
};

function verify(phase, facts, started) {
  const [stage, theme, view] = phase.split("-");
  assert.equal(facts.dark, theme === "dark", `${phase}: wrong theme`);
  if (stage === "empty" || stage === "unreachable") {
    assert.equal(facts.chip, null, `${phase}: the notice shows without an outdated backend`);
  }
  if (stage === "empty") {
    assert.deepEqual(facts.backends, [], `${phase}: backends listed`);
    if (view === "settings") {
      assert.equal(facts.backendsInNavigation, false, `${phase}: Backends is in Settings without an SSH backend`);
    }
    return;
  }
  if (stage === "unreachable") {
    assert.deepEqual(
      facts.backends.map(({ profileId, kind }) => [profileId, kind]),
      UNREACHABLE.map(({ id }) => [id, "unreachable"]),
      `${phase}: the real transport did not read every SSH backend as unreachable`,
    );
    const profiles = Object.fromEntries(facts.profiles.map((profile) => [profile.id, profile]));
    for (const { id, lacks } of UNREACHABLE) {
      assert.deepEqual(profiles[id]?.missingCapabilities, lacks, `${phase}: ${id} lacks the wrong capabilities`);
      assert.equal(profiles[id]?.protocolSupported, true, `${phase}: ${id} protocol`);
    }
    if (view === "settings") {
      assert.deepEqual(
        facts.rows.map(({ profileId, status }) => [profileId, status]),
        UNREACHABLE.map(({ id }) => [id, "Can't be reached"]),
        `${phase}: wrong rows`,
      );
    }
    return;
  }
  const app = started.appVersion;
  if (view === "titlebar") {
    const lines = [
      `This app runs Dure ${app}.`,
      "build-vm lacks features this app uses.",
      ...(stage === "many" ? ["Dure 0.2.95 has a fix old-box lacks."] : []),
    ];
    assert.equal(facts.chip?.tag, "BUTTON", `${phase}: the notice does not open Settings`);
    assert.equal(facts.chip.label, "Backend outdated", `${phase}: wrong label`);
    assert.deepEqual(facts.tooltip, [...lines, "Click to see your backends."], `${phase}: wrong tooltip`);
    assert.equal(facts.chip.name, facts.tooltip.join(" "), `${phase}: the accessible name differs from the tooltip`);
    return;
  }
  assert.equal(facts.backendsInNavigation, true, `${phase}: Backends is missing from Settings`);
  assert.deepEqual(
    facts.rows.map(({ profileId, status }) => [profileId, status]),
    SEEDED[stage],
    `${phase}: wrong rows`,
  );
}

const started = await receipt("started", 600_000);
const windowId = appWindowId();
const images = [];
const reports = {};
const artifacts = process.env.DURE_QA_ARTIFACT_ROOT ?? "artifacts/qa";
const imageDir = join(artifacts, `backend-release-chip-${proof}`);
mkdirSync(imageDir, { recursive: true });
for (const stage of STAGES) {
  await pinStage(stage);
  writeFileSync(join(home, "backend-release-stage"), stage);
  for (const theme of THEMES) {
    for (const view of VIEWS) {
      const phase = `${stage}-${theme}-${view}`;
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
console.log("PASS: the title bar warns about an outdated SSH backend and not an unreachable one, Settings → Backends shows each one's status, and an unreachable one says so, in light and dark", { imageDir });
