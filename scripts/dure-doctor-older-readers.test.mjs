import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import {
  OLDER_READER_LIMITS,
  OLDER_READER_NOTICES,
  isOlderReader,
  olderReaderNotices,
} from "../cli/lib/older-readers.mjs";
import { CONTROL_PLANE_CAPABILITIES } from "../cli/lib/control-plane-contract.mjs";
import { mutateOrchestrationIntegrations } from "../cli/lib/orchestration-integration.mjs";
import { orchestrationIntegrationDependency } from "../cli/lib/orchestration-integration-dependency.mjs";

const CLI = fileURLToPath(new URL("../cli/dure.mjs", import.meta.url));

/** What `dure doctor` says to a reader older than 0.2.94 on this build, whose
 * own backend lists this build's capabilities, with a catalog of
 * `profileCatalogBytes`. */
const noticesWith = (profileCatalogBytes) =>
  olderReaderNotices({ advertisedCapabilities: CONTROL_PLANE_CAPABILITIES.length, profileCatalogBytes });
const roots = [];

afterEach(() => {
  for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true });
});

describe("older readers", () => {
  it.each([
    ["0.2.93", true],
    ["0.2.90+0123abcd", true],
    ["0.1.200", true],
    ["0.2.94", false],
    ["0.2.119+7a2e2277aa73bcbb", false],
    ["1.0.0", false],
    ["fixture-v1", false],
    [null, false],
  ])("%s is older than 0.2.94: %s", (version, older) => {
    expect(isOlderReader(version)).toBe(older);
  });

  it("names each limit this computer passes", () => {
    const { capabilities, profileCatalogBytes } = OLDER_READER_LIMITS;
    expect(olderReaderNotices({ advertisedCapabilities: capabilities, profileCatalogBytes })).toEqual([]);
    expect(
      olderReaderNotices({ advertisedCapabilities: capabilities + 1, profileCatalogBytes }),
    ).toEqual([OLDER_READER_NOTICES.capabilities]);
    expect(
      olderReaderNotices({ advertisedCapabilities: capabilities, profileCatalogBytes: profileCatalogBytes + 1 }),
    ).toEqual([OLDER_READER_NOTICES.profileCatalog]);
    expect(olderReaderNotices({ advertisedCapabilities: null, profileCatalogBytes: null })).toEqual([]);
  });
});

/** A home whose Claude integration says `version` and whose profile catalog
 * holds `catalogBytes`. */
function home({ version, catalogBytes }) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-doctor-older-readers-"));
  roots.push(root);
  const dureHome = path.join(root, ".dure");
  fs.mkdirSync(dureHome, { recursive: true, mode: 0o700 });
  const [installed] = mutateOrchestrationIntegrations({
    action: "install",
    approval: true,
    provider: "claude",
    homeDirectory: root,
    dureHome,
    global: true,
    channel: "stable",
    cliScriptPath: CLI,
  });
  const receiptPath = path.join(installed.installRoot, "install-receipt.json");
  fs.writeFileSync(
    receiptPath,
    JSON.stringify({ ...JSON.parse(fs.readFileSync(receiptPath, "utf8")), version }),
  );
  // Doctor reads only the catalog's size here.
  fs.writeFileSync(path.join(dureHome, "backend-profiles.json"), " ".repeat(catalogBytes));
  return root;
}

function doctor(root, args) {
  const env = {
    ...process.env,
    HOME: root,
    DURE_HOME: path.join(root, ".dure"),
    DURE_APP_CHANNEL: "stable",
    DURE_CONTROL_PLANE_BIN: path.join(root, "no-control-plane"),
  };
  // A Chat Run's shell names its backend's home, which the catalog path prefers.
  for (const name of ["DURE_ORCHESTRATION_HOME", "DURE_BACKEND_PROFILE", "HEBBIAN_APP_CHANNEL"]) {
    delete env[name];
  }
  return spawnSync(process.execPath, [CLI, "doctor", ...args], { cwd: root, encoding: "utf8", env });
}

describe("dure doctor", () => {
  it("tells people who run an integration older than 0.2.94 to restart or update its sessions", () => {
    const root = home({ version: "0.2.90", catalogBytes: OLDER_READER_LIMITS.profileCatalogBytes + 1 });

    const json = doctor(root, ["--json"]);
    expect(json.status, json.stderr).toBe(0);
    const dependency = JSON.parse(json.stdout).dependencies.find(
      (candidate) => candidate.id === "orchestration-integration",
    );
    expect(dependency.ok).toBe(false);
    const notices = noticesWith(OLDER_READER_LIMITS.profileCatalogBytes + 1);
    expect(notices).toContain(OLDER_READER_NOTICES.profileCatalog);
    expect(dependency.details.find((detail) => detail.provider === "claude")).toMatchObject({
      status: "outdated",
      version: "0.2.90",
      notices,
    });
    expect(dependency.details.find((detail) => detail.provider === "codex").notices).toEqual([]);

    const text = doctor(root, []);
    expect(text.status, text.stderr).toBe(0);
    expect(text.stdout).toContain(
      "durable orchestration integration — dure integration install --global --approve-global-config\n" +
        notices.map((notice) => `    claude 0.2.90 — ${notice}\n`).join(""),
    );
  });

  it("says so once this computer's backend lists more capabilities than an older reader accepts", () => {
    const root = home({ version: "0.2.93", catalogBytes: 0 });
    const notices = (advertisedCapabilities) =>
      orchestrationIntegrationDependency({
        cliScriptPath: CLI,
        channel: "stable",
        homeDirectory: root,
        environment: { DURE_HOME: path.join(root, ".dure") },
        advertisedCapabilities,
      }).details.find((detail) => detail.provider === "claude").notices;
    expect(notices(OLDER_READER_LIMITS.capabilities)).toEqual([]);
    expect(notices(OLDER_READER_LIMITS.capabilities + 1)).toEqual([OLDER_READER_NOTICES.capabilities]);
  });

  it("says only the limits of an older reader this computer passes", () => {
    // A catalog at the limit passes nothing: what is said, if anything, is
    // this build's capability count, which the test above checks at the
    // limit and past it.
    const root = home({ version: "0.2.90", catalogBytes: OLDER_READER_LIMITS.profileCatalogBytes });
    const notices = noticesWith(OLDER_READER_LIMITS.profileCatalogBytes);
    expect(notices).not.toContain(OLDER_READER_NOTICES.profileCatalog);
    const text = doctor(root, []);
    expect(text.status, text.stderr).toBe(0);
    if (notices.length === 0) expect(text.stdout).not.toContain("0.2.94");
    else expect(text.stdout).toContain(notices.map((notice) => `    claude 0.2.90 — ${notice}\n`).join(""));
  });

  it("reports Codex hook trust as not verified with a run-once check command when installed", () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-doctor-codex-trust-"));
    roots.push(root);
    const dureHome = path.join(root, ".dure");
    fs.mkdirSync(dureHome, { recursive: true, mode: 0o700 });
    mutateOrchestrationIntegrations({
      action: "install",
      approval: true,
      provider: "codex",
      homeDirectory: root,
      dureHome,
      global: true,
      channel: "stable",
      cliScriptPath: CLI,
    });

    const json = doctor(root, ["--json"]);
    expect(json.status, json.stderr).toBe(0);
    const dependency = JSON.parse(json.stdout).dependencies.find(
      (candidate) => candidate.id === "orchestration-integration",
    );
    const codex = dependency.details.find((detail) => detail.provider === "codex");
    expect(codex.status).toBe("current");
    expect(codex.hookTrust).toBe("not_verified");
    expect(codex.hookTrustNote).toContain("dure schedule run-once");

    const text = doctor(root, []);
    expect(text.status, text.stderr).toBe(0);
    expect(text.stdout).toContain("codex — hook trust not verified:");
  });
});
