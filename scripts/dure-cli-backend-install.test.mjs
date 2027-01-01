import { spawn, spawnSync } from "node:child_process";
import { createHash, generateKeyPairSync, randomBytes, sign } from "node:crypto";
import {
  createReadStream,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  readlinkSync,
  realpathSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { gzipSync } from "node:zlib";
import { afterEach, describe, expect, it } from "vitest";
import {
  HOST_FACTS_SCRIPT,
  HOST_LINGERING_SCRIPT,
  hostDownloadCommand,
  hostInstallCommand,
  hostReadinessScript,
  hostRollbackScript,
} from "../cli/lib/backend-install-host.mjs";
import {
  backendInstallErrorReport,
  checkSshBackendInstall,
  formatBackendInstallCheckReport,
  formatBackendInstallReport,
  installSshBackend,
  updateSshBackend,
} from "../cli/lib/backend-install.mjs";
import {
  backendProfileAddErrorReport,
  formatBackendProfileRepinReport,
  repinSshBackendProfile,
} from "../cli/lib/backend-profile-add.mjs";
import { BACKEND_PROFILES_KIND, loadBackendProfiles } from "../cli/lib/backend-profiles.mjs";
import { backendSetupProgress, backendSetupProgressText } from "../cli/lib/backend-setup-command.mjs";
import { exchangeSshStdio } from "../cli/lib/backend-ssh-stdio.mjs";
import { exchangeSshBackendRequest } from "../cli/lib/backend-transport.mjs";
import {
  debDataArchive,
  debInstalledSizeFromHead,
  debInstalledSizeKiB,
} from "../cli/lib/deb-archive.mjs";
import {
  BACKEND_PAYLOAD_ROOT,
  LINUX_DEB_DURE_CLI_PAYLOAD,
  RELEASE_REPOSITORY,
  linuxBackendPayload,
  linuxDebPackage,
} from "../cli/lib/release-assets.mjs";
import { downloadVerifiedReleaseAsset } from "../cli/lib/release-download.mjs";
import {
  DURE_UPDATER_PUBLIC_KEY,
  verifyUpdaterSignature,
} from "../cli/lib/updater-signature.mjs";
import {
  LINUX_BACKEND_PAYLOAD_ROOT,
  LINUX_BACKEND_PAYLOADS,
  RELEASE_REPOSITORY as PUBLISHED_REPOSITORY,
  verifyUpdaterSignature as verifyPublishedSignature,
} from "./lib/public-release-contract.mjs";
import { homeWithOldInstall, hostHome, packageData, packageServer } from "./lib/backend-install-home.mjs";
import { LINUX_UPDATER_PACKAGES } from "./lib/release-feed.mjs";
import { sshBackendProfile } from "./lib/dure-cli-ssh-fixture.mjs";

const VERSION = "0.2.88";
const PAYLOAD = `Dure_backend_${VERSION}_linux_x86_64.tar.gz`;
/** The backend's instance: its data scope, as `backend.scope` answers it. */
const INSTANCE = `backend-scope-${"a1".repeat(24)}`;
// What a release from before the backend payloads has instead.
const DEB = `Dure_${VERSION}_amd64.deb`;
const GENERATION = "local-v1-0123456789abcdef0123456789abcdef";
/** Where a backend serves as `generation`: each generation has a socket of its
 * own name, in the folder of its Dure home. */
const socketPath = (generation) =>
  `/tmp/d.1000/b.0123456789abcdef/cp.${createHash("sha256").update(generation).digest("hex").slice(0, 32)}.sock`;
const CAPABILITIES = ["backend.transport.ssh_gateway", "projects.list", "sessions.list"];
const TRUSTED_KEY = {
  keyType: "ssh-ed25519",
  blob: "AAAAC3NzaC1lZDI1NTE5AAAAIfixture",
  fingerprint: `SHA256:${"f".repeat(43)}`,
};
const HOST = { id: "host-vm1", name: "VM", host: "vm.example.test", port: 22, user: "dure", auth: "auto" };
const BUILD_ID = "0.2.88+8c934ba45c70709e";
const INSTALL_ROOT = "/home/dure/.local/share/hebbian-ide-cli";
const PAYLOAD_KIB = 1000;
const INSTALLED_KIB = 1024;
const SOURCE_BUILD_GUIDE = "https://docs.dureai.dev/en/cli-and-automation#add-a-remote-backend";

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});

function scratch(prefix) {
  const root = mkdtempSync(join(tmpdir(), prefix));
  roots.push(root);
  return root;
}

/** A backend payload: one gzip member that unpacks to `kib` KiB. */
function payloadArchive(kib = PAYLOAD_KIB) {
  return gzipSync(Buffer.alloc(kib * 1024, 7));
}

/** One `ar` member: a 60-byte header and the data, padded to an even length. */
function arMember(name, data) {
  const field = (value, width) => String(value).padEnd(width, " ");
  const header = `${field(name, 16)}${field(0, 12)}${field(0, 6)}${field(0, 6)}${field(100644, 8)}${field(data.length, 10)}\`\n`;
  return Buffer.concat([Buffer.from(header, "latin1"), data, data.length % 2 ? Buffer.from("\n") : Buffer.alloc(0)]);
}

/** A gzip tar holding `./control`, as dpkg-deb writes it, and `md5sums`
 * of `md5sumsBytes` that don't compress, as a large package's do. */
function controlArchive(installedSizeKiB, md5sumsBytes = 0) {
  const root = scratch("dure-deb-control-");
  writeFileSync(
    join(root, "control"),
    `Package: dure\nVersion: ${VERSION}\nArchitecture: amd64\nInstalled-Size: ${installedSizeKiB}\n`,
  );
  const files = ["./control"];
  if (md5sumsBytes > 0) {
    writeFileSync(join(root, "md5sums"), randomBytes(md5sumsBytes));
    files.push("./md5sums");
  }
  const archive = join(root, "control.tar.gz");
  expect(spawnSync("tar", ["-czf", archive, "-C", root, ...files]).status).toBe(0);
  return readFileSync(archive);
}

/** A Debian package, as a release from before the backend payloads has. */
function debPackage(
  data,
  { dataName = "data.tar.gz", installedSizeKiB = INSTALLED_KIB, md5sumsBytes = 0 } = {},
) {
  return Buffer.concat([
    Buffer.from("!<arch>\n"),
    arMember("debian-binary", Buffer.from("2.0\n")),
    arMember("control.tar.gz", controlArchive(installedSizeKiB, md5sumsBytes)),
    arMember(dataName, data),
  ]);
}

/** A release signing key and a signer that writes Tauri's updater signature. */
function releaseKey() {
  const { publicKey, privateKey } = generateKeyPairSync("ed25519");
  const keyId = Buffer.from("0102030405060708", "hex");
  const raw = publicKey.export({ format: "der", type: "spki" }).subarray(-32);
  const key = Buffer.from(
    `untrusted comment: test key\n${Buffer.concat([Buffer.from("Ed"), keyId, raw]).toString("base64")}\n`,
  ).toString("base64");
  const signFor = (bytes, file) => {
    const signature = sign(null, createHash("blake2b512").update(bytes).digest(), privateKey);
    const comment = `timestamp:1\tfile:${file}`;
    const global = sign(null, Buffer.concat([signature, Buffer.from(comment)]), privateKey);
    return Buffer.from(
      `untrusted comment: fixture\n${Buffer.concat([Buffer.from("ED"), keyId, signature]).toString("base64")}\ntrusted comment: ${comment}\n${global.toString("base64")}\n`,
    ).toString("base64");
  };
  return { key, signFor };
}

/** A GitHub that publishes one release with one asset, by default the backend
 * payload, and its signature; a release from before the payloads has its
 * Debian package (`name: DEB`) instead. The asset's server answers a range
 * request with that range alone, as GitHub's does, unless `ranges` is false;
 * `ranged` lists each range asked for. */
function releaseServer({ bytes, signature, digest, status = 200, draft = false, ranges = true, name = PAYLOAD }) {
  const ranged = [];
  const fetchImpl = async (url, init) => {
    if (url === `https://api.github.com/repos/hebbianai/dure/releases/tags/v${VERSION}`) {
      if (status !== 200) return new Response("{}", { status });
      return Response.json({
        draft,
        assets: [
          { name, size: bytes.length, digest: `sha256:${digest ?? createHash("sha256").update(bytes).digest("hex")}` },
          { name: `${name}.sig`, size: signature.length, digest: "sha256:0" },
        ],
      });
    }
    const base = `https://github.com/hebbianai/dure/releases/download/v${VERSION}/`;
    if (url === `${base}${name}`) {
      const range = /^bytes=(\d+)-(\d+)$/.exec(init?.headers?.Range ?? "");
      if (range) ranged.push(init.headers.Range);
      if (!ranges || !range) return new Response(bytes);
      const [start, end] = [Number(range[1]), Number(range[2])];
      return new Response(bytes.subarray(start, end + 1), {
        status: 206,
        headers: { "Content-Range": `bytes ${start}-${end}/${bytes.length}` },
      });
    }
    if (url === `${base}${name}.sig`) return new Response(signature);
    return new Response("missing", { status: 404 });
  };
  return { fetchImpl, ranged };
}

async function refusal(promise) {
  try {
    await promise;
  } catch (error) {
    return error;
  }
  throw new Error("expected a refusal");
}

describe("the installer's fixed parts", () => {
  it("names the same updater key as the app", () => {
    const config = JSON.parse(readFileSync(new URL("../src-tauri/tauri.conf.json", import.meta.url), "utf8"));
    expect(DURE_UPDATER_PUBLIC_KEY).toBe(config.plugins.updater.pubkey);
  });

  it("downloads the backend payloads the release scripts publish, from the same repository", () => {
    for (const arch of ["x86_64", "aarch64"]) {
      const published = LINUX_BACKEND_PAYLOADS.find((entry) => entry.arch === arch);
      expect(linuxBackendPayload(arch, VERSION)).toBe(published.file(VERSION));
    }
    expect(LINUX_BACKEND_PAYLOADS).toHaveLength(2);
    expect(linuxBackendPayload("riscv64", VERSION)).toBeNull();
    expect(RELEASE_REPOSITORY).toBe(PUBLISHED_REPOSITORY);
  });

  it("accepts and refuses exactly the signatures the release scripts do", () => {
    const root = scratch("dure-signature-");
    const file = join(root, PAYLOAD);
    writeFileSync(file, "payload bytes");
    const { key, signFor } = releaseKey();
    const signature = signFor(readFileSync(file), PAYLOAD);
    const otherKey = releaseKey().key;
    for (const verifyWith of [verifyUpdaterSignature, verifyPublishedSignature]) {
      expect(() => verifyWith(file, key, signature)).not.toThrow();
      expect(() => verifyWith(file, otherKey, signature)).toThrow("release_updater_signature_invalid");
    }
    expect(verifyUpdaterSignature(file, key, signature)).toEqual({ timestamp: "1", file: PAYLOAD });
  });

  it("unpacks the payload's top entry that Linux packaging writes", () => {
    expect(BACKEND_PAYLOAD_ROOT).toBe(LINUX_BACKEND_PAYLOAD_ROOT);
  });

  it("falls back to the Debian packages the release scripts publish, and the payload's place in them", () => {
    for (const arch of ["x86_64", "aarch64"]) {
      const published = LINUX_UPDATER_PACKAGES.find((entry) => entry.platform === `linux-${arch}-deb`);
      expect(linuxDebPackage(arch, VERSION)).toBe(published.file(VERSION));
    }
    expect(linuxDebPackage("riscv64", VERSION)).toBeNull();
    const config = JSON.parse(readFileSync(new URL("../src-tauri/tauri.conf.json", import.meta.url), "utf8"));
    expect(LINUX_DEB_DURE_CLI_PAYLOAD).toBe(`usr/lib/${config.productName}/resources/${LINUX_BACKEND_PAYLOAD_ROOT}`);
  });
});

describe("Debian package data", () => {
  it("finds the data archive's exact byte range and the installed size", () => {
    const root = scratch("dure-deb-");
    const data = Buffer.from("gzip bytes of the installed files");
    const file = join(root, DEB);
    const bytes = debPackage(data, { installedSizeKiB: 491256 });
    writeFileSync(file, bytes);

    const { offset, size } = debDataArchive(file);

    expect(bytes.subarray(offset, offset + size)).toEqual(data);
    expect(debInstalledSizeKiB(file)).toBe(491256);
  });

  it("refuses another compression and anything that is not a package", () => {
    const root = scratch("dure-deb-");
    writeFileSync(join(root, "xz.deb"), debPackage(Buffer.from("x"), { dataName: "data.tar.xz" }));
    writeFileSync(join(root, "text.deb"), "not an archive");

    expect(() => debDataArchive(join(root, "xz.deb"))).toThrow("deb_archive_compression_unsupported");
    expect(() => debDataArchive(join(root, "text.deb"))).toThrow("deb_archive_invalid");
  });

  it("finds the control member in a package's head the way the whole package reads", () => {
    const bytes = debPackage(randomBytes(200 * 1024), { installedSizeKiB: 4321 });
    expect(debInstalledSizeFromHead(bytes.subarray(0, 64 * 1024))).toEqual({ sizeKiB: 4321 });
    expect(debInstalledSizeFromHead(bytes.subarray(0, 100))).toEqual({
      needBytes: expect.any(Number),
    });
    expect(() => debInstalledSizeFromHead(Buffer.from("not a package"))).toThrow(
      "deb_archive_invalid",
    );
  });
});

describe("streaming to the host", () => {
  it("sends exactly the payload's bytes on the command's stdin", async () => {
    const root = scratch("dure-ssh-stream-");
    const file = join(root, PAYLOAD);
    const bytes = payloadArchive(300);
    writeFileSync(file, bytes);

    const exchange = await exchangeSshStdio(["cat"], createReadStream(file), {
      deadlineMs: 10_000,
      maxResponseBytes: 1024 * 1024,
    });

    expect(exchange.kind).toBe("success");
    expect(exchange.stdout).toEqual(bytes);
  });
});

describe("verified release download", () => {
  const bytes = payloadArchive(1);

  function download(server, key) {
    return downloadVerifiedReleaseAsset({
      version: VERSION,
      name: PAYLOAD,
      directory: scratch("dure-release-"),
      fetchImpl: server.fetchImpl,
      publicKey: key,
    });
  }

  it("keeps a package whose digest and signature both match", async () => {
    const { key, signFor } = releaseKey();
    const asset = await download(releaseServer({ bytes, signature: signFor(bytes, PAYLOAD) }), key);

    expect(readFileSync(asset.file)).toEqual(bytes);
    expect(asset.sha256).toBe(createHash("sha256").update(bytes).digest("hex"));
  });

  it("tells the package's recorded size before it asks for any of it", async () => {
    const { key, signFor } = releaseKey();
    const server = releaseServer({ bytes, signature: signFor(bytes, PAYLOAD) });
    const asked = [];
    const heard = [];
    await downloadVerifiedReleaseAsset({
      version: VERSION, name: PAYLOAD, directory: scratch("dure-release-"), publicKey: key,
      fetchImpl: (url, init) => {
        asked.push(new URL(url).pathname.split("/").at(-1));
        return server.fetchImpl(url, init);
      },
      onStart: (start) => heard.push({ start, asked: [...asked] }),
    });

    expect(heard).toEqual([{ start: { size: bytes.length }, asked: [`v${VERSION}`] }]);
  });

  it("refuses bytes the release did not record", async () => {
    const { key, signFor } = releaseKey();
    const error = await refusal(
      download(releaseServer({ bytes, signature: signFor(bytes, PAYLOAD), digest: "0".repeat(64) }), key),
    );
    expect(error.code).toBe("release_asset_mismatch");
  });

  it("refuses a signature by another key or for another file", async () => {
    const { key, signFor } = releaseKey();
    const other = releaseKey();
    const otherKey = await refusal(download(releaseServer({ bytes, signature: other.signFor(bytes, PAYLOAD) }), key));
    const otherFile = await refusal(
      download(releaseServer({ bytes, signature: signFor(bytes, `Dure_backend_${VERSION}_linux_aarch64.tar.gz`) }), key),
    );

    expect(otherKey.code).toBe("release_signature_invalid");
    expect(otherFile.code).toBe("release_signature_invalid");
    expect(otherFile.message).toContain("signed for another file");
  });

  it("stops reading a signature that is far larger than any signature", async () => {
    const { key, signFor } = releaseKey();
    const server = releaseServer({ bytes, signature: signFor(bytes, PAYLOAD) });
    const oversized = async (url) =>
      url.endsWith(".sig") ? new Response(Buffer.alloc(1024 * 1024, 65)) : server.fetchImpl(url);

    const error = await refusal(download({ fetchImpl: oversized }, key));

    expect(error.code).toBe("release_signature_invalid");
    expect(error.message).toContain("response too large");
  });

  it("says when this version has no published release", async () => {
    const { key, signFor } = releaseKey();
    const missing = await refusal(download(releaseServer({ bytes, signature: signFor(bytes, PAYLOAD), status: 404 }), key));
    const draft = await refusal(download(releaseServer({ bytes, signature: signFor(bytes, PAYLOAD), draft: true }), key));

    expect(missing.code).toBe("release_unavailable");
    expect(draft.code).toBe("release_unavailable");
  });
});

const STEP = "dure-backend-install step";
const json = (value) => JSON.stringify(value);

function factsOutput({
  system = "Linux",
  machine = "x86_64",
  longBit = "64",
  libc = "glibc 2.39",
  freeKiB = "50000000",
  flock = "/usr/bin/flock",
  installed,
  running,
  login = [],
} = {}) {
  return [
    `system=${system}`,
    `machine=${machine}`,
    `longBit=${longBit}`,
    `libc=${libc}`,
    `freeKiB=${freeKiB}`,
    `flock=${flock}`,
    ...(installed === undefined ? [] : [`installed=${installed}`]),
    ...(running === undefined ? [] : [`running=${running}`]),
    ...login,
    "",
  ].join("\n");
}

/** The facts of an SSH login that the host ends at logout, as logind and
 * loginctl state them, of a user who does not linger. */
const ENDS_AT_LOGOUT = [
  "loginUser=dure",
  "KillOnlyUsers=",
  "KillExcludeUsers=",
  "KillUserProcesses=yes",
  "Linger=no",
];

/** What the host prints for a good install; `running` is the backend after activation. */
function installOutput({ running = `${INSTALL_ROOT}/versions/${BUILD_ID}/bin/dure-control-plane` } = {}) {
  return [
    `${STEP} extract`,
    `${STEP} backup`,
    `${STEP} install`,
    json({ schemaVersion: 1, buildId: BUILD_ID, installRoot: INSTALL_ROOT }),
    `${STEP} activate`,
    "(node:42) ExperimentalWarning: a warning on stderr",
    json({ status: "ready", authority: { backendId: "dure-local", generation: GENERATION } }),
    `${STEP} running`,
    json({ backendId: "dure-local", generation: GENERATION, controlPlaneIdentity: { executablePath: running } }),
    "",
  ].join("\n");
}

function readinessOutput({
  releases = [],
  dependencies = [],
  boot = ["system=running", "Linger=yes", "UnitFileState=enabled", "ActiveState=active"],
} = {}) {
  return [
    `${STEP} releases`,
    ...releases,
    `${STEP} boot`,
    ...boot,
    `${STEP} prepare`,
    json({
      kind: "dure.backend.prepare",
      dependencies: [
        {
          id: "claude-chat-runtime",
          label: "Claude chat runtime",
          ok: false,
          state: "not_provisioned",
          fixCommand: "dure backend prepare",
          guidance: "… downloading it here failed (download_failed) …",
        },
      ],
    }),
    `${STEP} check`,
    // `dure doctor --json` prints indented JSON over many lines.
    JSON.stringify(
      {
        schemaVersion: 1,
        dependencies: [
          ...dependencies,
          {
            id: "terminal-launch-integration",
            label: "terminal-session launch\u001b[2J integration",
            ok: false,
            state: "unavailable",
            guidance: "Open the Dure app on this host once to publish it.\u0007",
          },
          { id: "claude-chat-runtime", label: "Claude chat runtime", ok: false, guidance: "stale" },
          { id: "dure-skills", label: "Dure skills", ok: true, fixCommand: "dure skills install --global" },
        ],
      },
      null,
      2,
    ),
    "",
  ].join("\n");
}

const success = (stdout) => ({ kind: "success", stdout: Buffer.from(stdout) });

/** What a host prints that can't download the package itself. */
const cannotDownload = (reason = "it has no curl") => ({
  kind: "nonzero",
  code: 76,
  stdout: Buffer.from(`${STEP} lock\n${STEP} download\n${reason}\n`),
});

/**
 * A Linux host behind the SSH exchange. It answers the read-only facts, can't
 * download the package itself unless `download` does, takes the streamed archive and reports each install step, rolls back on request,
 * serves the backend a pin reads, and reports what is not ready yet.
 */
function linuxHost({
  facts = factsOutput(),
  download = () => cannotDownload(),
  install = () => success(installOutput()),
  readiness = () => success(readinessOutput()),
  lingering = () => success("Linger=yes\n"),
  rollback = () => success("restored\n"),
  previous = () => success(json({ state: "none" })),
  scheduleList,
  backendId = "dure-local",
  instanceId = INSTANCE,
  release = VERSION,
} = {}) {
  const calls = [];
  // What it was asked to download, and by which run.
  const downloads = [];
  const streamed = [];
  const knownHosts = [];
  const tokens = [];
  const roots = [];
  const downgrades = [];
  const deadlines = {};
  const sshExchange = async (argv, input, options) => {
    const command = argv.at(-1);
    const file = argv.find((arg) => arg.startsWith("UserKnownHostsFile="))?.slice(19);
    knownHosts.push(file === undefined ? null : readFileSync(file, "utf8"));
    const [, run, entry, older, url, size] =
      /^\/bin\/sh -c '.*' dure-backend-install ([0-9a-f]{32}) (\S+) '(allow-downgrade)?' '(\S+)' '(\d+)'$/s.exec(command) ?? [];
    if (run !== undefined) {
      const asked = { root: entry, allowDowngrade: older !== undefined, url, size: Number(size) };
      expect(command).toBe(hostDownloadCommand(run, asked));
      downloads.push(asked);
      tokens.push(run);
      return download({ command, input, options, token: run });
    }
    // The install names its run, the payload's tar entry, then whether it may
    // downgrade; the rollback and the check that follow must name the same run.
    const [, token, root, downgrade] =
      /^\/bin\/sh -c '.*' dure-backend-install ([0-9a-f]{32}) (\S+)( allow-downgrade)?$/s.exec(command) ?? [];
    const allowDowngrade = downgrade !== undefined;
    if (token !== undefined && command === hostInstallCommand(token, { root, allowDowngrade })) {
      tokens.push(token);
      roots.push(root);
      downgrades.push(allowDowngrade);
      calls.push("install");
      const chunks = [];
      for await (const chunk of input) chunks.push(chunk);
      streamed.push(Buffer.concat(chunks));
      return install();
    }
    if (command === "/bin/sh -s") {
      const script = input.toString("utf8");
      const named = [
        [HOST_FACTS_SCRIPT, "facts", () => success(facts)],
        [HOST_LINGERING_SCRIPT, "lingering", lingering],
        [hostRollbackScript(tokens.at(-1) ?? "0".repeat(32)), "rollback", rollback],
        [hostReadinessScript(tokens.at(-1) ?? "0".repeat(32)), "readiness", readiness],
        [`'${INSTALL_ROOT}/versions/${BUILD_ID}/bin/dure' backend previous --json </dev/null 2>/dev/null\n`, "previous", previous],
      ].find(([known]) => known === script);
      if (named) {
        calls.push(named[1]);
        return named[2]();
      }
      calls.push("descriptor");
      return success(json({ backendId, generation: GENERATION, socketPath: socketPath(GENERATION) }));
    }
    const request = JSON.parse(input.toString("utf8"));
    calls.push(request.operation === "backend.ping" ? "ping" : request.operation);
    deadlines[request.operation] = options?.deadlineMs;
    if (request.operation === "schedule.list" && scheduleList === "timeout") return { kind: "timeout" };
    // A pin asks the backend it pinned for its instance and its release.
    const results = {
      "backend.scope": { schemaVersion: 1, scopeId: instanceId },
      "backend.release": { schemaVersion: 1, version: release },
      "schedule.list": request.expected.requiredCapabilities.includes("schedule.removal_pause_v1")
        ? scheduleList : { schemaVersion: 1, complete: true, schedules: [] },
    };
    return success(
      json({
        schemaVersion: 1,
        apiVersion: "dure.backend-transport/v1",
        kind: "dure.backend.response",
        requestId: request.requestId,
        backend: {
          id: backendId,
          generation: GENERATION,
          protocol: { major: 1, minor: 0 },
          capabilities: scheduleList ? [...CAPABILITIES, "schedule.list", "schedule.removal_pause_v1", "schedule.progress_v1"] : CAPABILITIES,
          observedAtMs: Date.now(),
        },
        result: results[request.operation] ?? { schemaVersion: 1, status: "ready" },
      }),
    );
  };
  return { calls, downloads, streamed, knownHosts, roots, downgrades, deadlines, sshExchange };
}

describe("dure backend install", () => {
  const bytes = payloadArchive();

  const TRUSTED = { ...HOST, trust: { state: "trusted", keys: [TRUSTED_KEY] } };
  const UNTRUSTED = { ...HOST, trust: { state: "untrusted", advice: "Dure stopped trusting its key." } };

  function machine(
    host,
    { fetchImpl, signer, publicKey, allowDowngrade, lookupHost = async () => TRUSTED, release, digest } = {},
  ) {
    const root = scratch("dure-backend-install-");
    writeFileSync(
      join(root, "backend-profiles.json"),
      `${json({
        schemaVersion: 1,
        kind: BACKEND_PROFILES_KIND,
        profiles: [sshBackendProfile({ id: "other", defaultProfile: true })],
      })}\n`,
      { mode: 0o600 },
    );
    const { key, signFor } = releaseKey();
    const published = release ?? { bytes, name: PAYLOAD };
    const server = releaseServer({
      ...published,
      signature: (signer ?? signFor)(published.bytes, published.name),
      digest,
    });
    const environment = { DURE_HOME: root };
    const temporaryRoot = scratch("dure-backend-install-download-");
    const requests = [];
    const progress = [];
    const given = {
      environment,
      loadCatalog: async () => loadBackendProfiles({ environment }),
      lookupHost,
      pinHostKeys: async () => null,
      sshExchange: host.sshExchange,
      packageVersion: VERSION,
      allowDowngrade,
      fetchImpl: async (url, init) => {
        requests.push(url);
        return (fetchImpl ?? server.fetchImpl)(url, init);
      },
      publicKey: publicKey ?? key,
      temporaryRoot,
      onProgress: (event) => progress.push(event),
    };
    return {
      requests,
      progress,
      temporaryRoot,
      profiles: () => loadBackendProfiles({ environment }).profiles.map((profile) => profile.id),
      // The app SSH Host each profile is the backend of, or null before any.
      hostLinks: () => {
        const path = join(root, "backend-hosts.json");
        return existsSync(path) ? JSON.parse(readFileSync(path, "utf8")).links : null;
      },
      run: () => installSshBackend({ profileId: "vm-1", hostId: HOST.id }, given),
      // `dure backend check` on the same computer, host and release.
      check: () => checkSshBackendInstall({ profileId: "vm-1", hostId: HOST.id }, given),
    };
  }

  it.each([0, 1, 3])("reports only the %i schedules paused by removal after pinning", async (count) => {
    const schedule = (scheduleId, extra = {}) => ({
      schemaVersion: 1, scheduleId, revision: 4, name: scheduleId, enabled: false, expression: "0 9 * * *", timezone: "UTC",
      runTemplate: { projectId: "shop", providerId: "codex", prompt: "Review" }, createdAtMs: 1, updatedAtMs: 2, ...extra,
    });
    const schedules = [
      schedule("active", { enabled: true }),
      schedule("auto", { autoPause: { reason: "no_turn", atMs: 2 } }),
      ...Array.from({ length: count }, (_, i) => schedule("daily-" + i, { pausedByRemoval: true })),
      schedule("person"),
    ];
    const host = linuxHost({ scheduleList: { schemaVersion: 1, complete: true, schedules } });
    const report = await machine(host).run();
    expect(host.calls.indexOf("schedule.list")).toBeGreaterThan(host.calls.indexOf("backend.release"));
    expect(report.removalPausedSchedules).toEqual(count === 1 ? { count, scheduleId: "daily-0", revision: 4 } : { count });
    const text = formatBackendInstallReport(report);
    if (count === 0) expect(text).not.toContain("from before");
    else expect(text.split("\n").at(-1)).toBe(count === 1
      ? "1 schedule from before is paused. Turn it on again in Automations."
      : "3 schedules from before are paused. Turn them on again in Automations.");
  });

  it.each([undefined, "timeout", { schemaVersion: 1, complete: false, schedules: [] }])(
    "keeps setup successful without a complete schedule list (%j)", async (scheduleList) => {
      const report = await machine(linuxHost({ scheduleList })).run();
      expect(report.removalPausedSchedules).toEqual({ count: 0 });
      expect(formatBackendInstallReport(report)).not.toContain("from before");
    },
  );

  it("reads the host, installs this release, pins it, then reports what is not ready yet", async () => {
    const host = linuxHost();
    const { run, profiles, hostLinks, temporaryRoot } = machine(host);

    const report = await run();

    expect(host.calls).toEqual(["facts", "install", "descriptor", "ping", "backend.scope", "backend.release", "readiness"]);
    expect(host.streamed).toEqual([bytes]);
    expect(host.roots).toEqual([BACKEND_PAYLOAD_ROOT]);
    expect(report).toMatchObject({
      kind: "dure.backend.install",
      hostId: HOST.id,
      release: { version: VERSION, package: PAYLOAD },
      previousRelease: null,
      cli: { buildId: BUILD_ID },
      profile: { id: "vm-1", expected: { generation: GENERATION } },
    });
    expect(report.readiness).toEqual({
      checked: true,
      missing: [
        {
          id: "terminal-launch-integration",
          label: "terminal-session launch [2J integration",
          state: "unavailable",
          fixCommand: null,
          guidance: "Open the Dure app on this host once to publish it.",
        },
        {
          id: "claude-chat-runtime",
          label: "Claude chat runtime",
          state: "not_provisioned",
          fixCommand: "dure backend prepare",
          guidance: "… downloading it here failed (download_failed) …",
        },
      ],
    });
    const text = formatBackendInstallReport(report);
    expect(text).toContain(`Not ready yet on ${HOST.name} (${HOST.id})`);
    // Signing a provider in on the host is the next step after any install.
    expect(text.split("\n").at(-1)).toBe(
      "To run agents there, sign a provider in on its host: dure accounts add PROVIDER --backend vm-1 " +
        "(see dure accounts help).",
    );
    expect(profiles()).toEqual(["other", "vm-1"]);
    // With the instance and release it pinned, for an automatic re-pin.
    expect(hostLinks()).toEqual([{ profileId: "vm-1", hostId: HOST.id, generation: GENERATION, instanceId: INSTANCE, release: VERSION }]);
    expect(readdirSync(temporaryRoot)).toEqual([]);
  });

  it("names the missing inbox integration separately from sign-in, only for the provider that needs it", async () => {
    const dependencies = [{
      id: "orchestration-integration", label: "durable orchestration integration", ok: false,
      fixCommand: "dure integration install --global --approve-global-config",
      details: [
        { provider: "codex", status: "current" },
        { provider: "claude", status: "missing", installRoot: "/private", fixCommand: "untrusted" },
      ],
    }];
    const host = linuxHost({ readiness: () => success(readinessOutput({ dependencies })) });
    const report = await machine(host).run();
    const text = formatBackendInstallReport(report);
    expect(text).toContain("dure send --backend");
    expect(text).toContain("dure integration install --global --provider claude --approve-global-config");
    expect(text).not.toContain("--provider codex");
    expect(JSON.stringify(report.readiness)).not.toMatch(/private|untrusted/);
  });

  it("keeps other provider findings alongside a missing inbox and ignores unknown providers", async () => {
    const dependencies = [{
      id: "orchestration-integration", label: "durable orchestration integration", ok: false,
      details: [{ provider: "codex", status: "outdated" }, { provider: "claude", status: "missing" },
        null, { provider: "untrusted", status: "missing" }],
    }];
    const host = linuxHost({ readiness: () => success(readinessOutput({ dependencies })) });
    const report = await machine(host).run();
    const text = formatBackendInstallReport(report);
    expect(text).toContain("running terminal agent");
    expect(text).toContain("claude (missing): dure integration install --global --provider claude --approve-global-config");
    expect(text).toContain("codex (outdated): dure integration status --global --provider codex");
    expect(text).not.toContain("untrusted");
    expect(report.readiness.missing[0].fixCommand).toBeNull();
  });

  it("says which older releases the host removed, and why another stays", async () => {
    const cleanup = {
      kind: "dure.releases.cleanup",
      integrations: [{ provider: "claude", state: "needs_approval", command: "dure integration update\u001b[2J --global" }],
      removed: [{ id: "0.2.1+a", version: "0.2.1", bytes: 262 * 1024 * 1024 }],
      kept: [
        { id: "0.2.2+b", version: "0.2.2", uses: [{ use: "process", by: [7] }] },
        { id: BUILD_ID, version: VERSION, uses: [{ use: "current", by: ["/x"] }] },
      ],
      changed: [],
      unrecognized: [],
      unfinished: [],
      unknown: null,
    };
    const { run } = machine(
      linuxHost({ readiness: () => success(readinessOutput({ releases: [JSON.stringify(cleanup)] })) }),
    );

    const report = await run();

    expect(report.cleanup).toMatchObject({ removed: [{ version: "0.2.1" }], unknown: null });
    expect(report.readiness.checked).toBe(true);
    expect(formatBackendInstallReport(report).split("\n")).toEqual(
      expect.arrayContaining([
        "Claude's Dure integration there stays on its older release: it was changed, or this release asks for more. To approve this one: dure integration update [2J --global",
        "Removed 1 older Dure release there, 262 MiB: 0.2.1",
        "Dure 0.2.2 stays there, used by 1 running process",
      ]),
    );
  });

  it("goes on when the host's cleanup fails, and says it did not finish", async () => {
    for (const [releases, said] of [
      [['{"kind":"dure.releases.error","error":{"code":"releases_not_current","message":"another release is installed"}}'], "another release is installed"],
      [["/bin/sh: killed"], "/bin/sh: killed"],
      [['{"kind":"dure.releases.cleanup","integrations":[null],"removed":[7],"kept":[{"uses":[null]}],"unknown":"nothing readable"}'], null],
    ]) {
      const { run, profiles } = machine(
        linuxHost({ readiness: () => success(readinessOutput({ releases })) }),
      );

      const report = await run();

      expect(profiles()).toEqual(["other", "vm-1"]);
      expect(report.readiness.checked).toBe(true);
      expect(formatBackendInstallReport(report)).toContain(
        said === null
          ? "No older Dure release was removed there: nothing readable"
          : `The cleanup of older Dure releases there did not finish: ${said}`,
      );
    }
  });

  it("says whether the host starts its backend again, and what to run when it does not", async () => {
    const started = machine(linuxHost());
    const refused = machine(
      linuxHost({
        readiness: () =>
          success(
            readinessOutput({
              boot: [
                "system=running",
                "Could not enable linger: Access denied\u001b[2J",
                "Linger=no",
                "UnitFileState=enabled",
                "ActiveState=inactive",
              ],
            }),
          ),
      }),
    );

    const startedText = formatBackendInstallReport(await started.run());
    const refusedText = formatBackendInstallReport(await refused.run());

    const startsAgain = `${HOST.name} (${HOST.id}) starts its backend again when it restarts.`;
    expect(startedText).toContain(startsAgain);
    expect(refusedText).not.toContain(startsAgain);
    expect(refusedText).toMatch(/✗ start when the host boots — .*sudo loginctl enable-linger \$USER.*Access denied \[2J\)/);
    expect(refused.profiles()).toEqual(["other", "vm-1"]);
  });

  it("streams nothing to the host when the package is not signed with the release key", async () => {
    const host = linuxHost();
    const { run, profiles } = machine(host, { signer: releaseKey().signFor });

    const error = await refusal(run());

    expect(error.code).toBe("release_signature_invalid");
    expect(host.calls).toEqual(["facts"]);
    expect(host.streamed).toEqual([]);
    expect(profiles()).toEqual(["other"]);
  });

  it.each([
    ["musl libc", { libc: "musl libc (x86_64)" }, "musl libc"],
    ["glibc older than the control plane needs", { libc: "glibc 2.31" }, "glibc 2.31; Dure needs 2.34"],
    ["a 32-bit userland on a 64-bit kernel", { machine: "aarch64", longBit: "32" }, "32-bit userland"],
  ])("refuses %s before downloading, and names the source build", async (_name, facts, detail) => {
    const host = linuxHost({ facts: factsOutput(facts) });
    const { run, requests } = machine(host);

    const error = await refusal(run());

    expect(error.message).toContain(detail);
    expect(error.message).toContain(SOURCE_BUILD_GUIDE);
    expect(requests).toEqual([]);
    expect(host.calls).toEqual(["facts"]);
  });

  it("sends a Mac to the app and downloads nothing", async () => {
    const host = linuxHost({ facts: factsOutput({ system: "Darwin", machine: "arm64" }) });
    const { run, requests } = machine(host);

    const error = await refusal(run());

    expect(error.code).toBe("backend_install_host_is_mac");
    expect(error.message).toContain("install the Dure app on that Mac");
    expect(requests).toEqual([]);
  });

  it("strips control characters from what the host reports about itself", async () => {
    const host = linuxHost({ facts: factsOutput({ system: "Plan9\u001b]0;title\u0007", machine: "mips‮" }) });
    const { run } = machine(host);

    const error = await refusal(run());

    expect(error.code).toBe("backend_install_host_unsupported");
    expect(error.message).toContain("that host is Plan9 ]0;title mips");
    expect(error.message).not.toMatch(/[\u0000-\u001f\u007f-\u009f‮]/);
  });

  it("refuses a host without room for the release before streaming it", async () => {
    const host = linuxHost({ facts: factsOutput({ freeKiB: String(PAYLOAD_KIB) }) });
    const { run } = machine(host);

    const error = await refusal(run());

    expect(error.code).toBe("backend_install_disk_insufficient");
    // Twice the payload's 1000 KiB, and 64 MiB for the backend's own files.
    expect(error.message).toContain("installing needs 66 MB");
    expect(error.message).toContain(SOURCE_BUILD_GUIDE);
    expect(host.calls).toEqual(["facts"]);
  });

  it("asks for the room dure backend check says it needs, so the check says yes exactly when it installs", async () => {
    // A payload that unpacks to one byte over 1000 KiB, so rounding counts.
    const payload = gzipSync(Buffer.alloc(PAYLOAD_KIB * 1024 + 1, 7));
    for (const { release, neededKiB } of [
      // Twice the payload's 1001 KiB, and 64 MiB for the backend's own files.
      { release: { bytes: payload, name: PAYLOAD }, neededKiB: 2 * (PAYLOAD_KIB + 1) + 64 * 1024 },
      // A release from before the payloads: twice its package's installed size.
      { release: { bytes: debPackage(payloadArchive(10)), name: DEB }, neededKiB: 2 * INSTALLED_KIB },
    ]) {
      for (const freeKiB of [neededKiB - 1, neededKiB]) {
        const host = linuxHost({ facts: factsOutput({ freeKiB: String(freeKiB) }) });
        const { run, check } = machine(host, { release });

        const checked = await check();

        expect(checked.release.package).toBe(release.name);
        expect(checked.space).toEqual({ neededBytes: neededKiB * 1024, freeBytes: freeKiB * 1024 });
        if (freeKiB < neededKiB) {
          const error = await refusal(run());
          expect(checked.refusal).toEqual({ code: error.code, message: error.message });
          expect(error.code).toBe("backend_install_disk_insufficient");
          expect(host.calls).toEqual(["facts", "facts"]);
        } else {
          expect(checked.refusal).toBeNull();
          expect(await run()).toMatchObject({ kind: "dure.backend.install", release: checked.release });
        }
      }
    }
  });

  it("installs a release from before the backend payloads from its Debian package", async () => {
    const data = payloadArchive(10);
    const host = linuxHost();
    const { run, requests } = machine(host, { release: { bytes: debPackage(data), name: DEB } });

    const report = await run();

    expect(report.release).toMatchObject({ version: VERSION, package: DEB });
    // Only the package's data member goes, unpacked where the package keeps the payload.
    expect(host.streamed).toEqual([data]);
    expect(host.roots).toEqual([`./${LINUX_DEB_DURE_CLI_PAYLOAD}`]);
    expect(requests.filter((url) => url.includes("/releases/download/")).sort()).toEqual([
      `https://github.com/hebbianai/dure/releases/download/v${VERSION}/${DEB}`,
      `https://github.com/hebbianai/dure/releases/download/v${VERSION}/${DEB}.sig`,
    ]);
  });

  it("refuses a payload whose trailer can't give its unpacked size, before streaming it", async () => {
    for (const [bytes, detail, checked] of [
      // Bytes that don't compress: the trailer records less than the archive,
      // as a size cut by its 4 GiB modulo would. The check refuses it too.
      [gzipSync(randomBytes(64 * 1024)), "so its unpacked size is unknown", "refused"],
      // Two gzip members, which the release never writes: the last trailer
      // gives the last member's size only. The check reads that trailer alone.
      [Buffer.concat([payloadArchive(), payloadArchive(2)]), "it is not one gzip member", "cannot tell"],
    ]) {
      const host = linuxHost();
      const { run, check } = machine(host, { release: { bytes, name: PAYLOAD } });

      const error = await refusal(run());

      expect(error.code).toBe("backend_install_package_unreadable");
      expect(error.message).toContain(detail);
      expect(host.calls).toEqual(["facts"]);
      if (checked === "refused") {
        expect((await refusal(check())).code).toBe("backend_install_package_unreadable");
      }
    }
  });

  it("refuses a payload that is not a gzip archive before streaming it", async () => {
    const host = linuxHost();
    const text = Buffer.from("a signed asset that is not an archive");
    const { key, signFor } = releaseKey();
    const { run } = machine(host, {
      fetchImpl: releaseServer({ bytes: text, signature: signFor(text, PAYLOAD) }).fetchImpl,
      publicKey: key,
    });

    const error = await refusal(run());

    expect(error.code).toBe("backend_install_package_unreadable");
    expect(error.message).toContain("not a gzip archive");
    expect(host.calls).toEqual(["facts"]);
  });

  it("has a host that ends the user's processes at logout let the user linger before it installs", async () => {
    const host = linuxHost({ facts: factsOutput({ login: ENDS_AT_LOGOUT }) });
    const { run, profiles } = machine(host);

    const report = await run();

    expect(host.calls).toEqual([
      "facts",
      "lingering",
      "install",
      "descriptor",
      "ping",
      "backend.scope",
      "backend.release",
      "readiness",
    ]);
    expect(host.streamed).toEqual([bytes]);
    expect(report.profile.expected.generation).toBe(GENERATION);
    expect(profiles()).toEqual(["other", "vm-1"]);
  });

  it("asks nothing of a host that keeps a lingering user's processes", async () => {
    const lingering = ENDS_AT_LOGOUT.map((line) => (line === "Linger=no" ? "Linger=yes" : line));
    const host = linuxHost({ facts: factsOutput({ login: lingering }) });

    await machine(host).run();

    expect(host.calls).toEqual(["facts", "install", "descriptor", "ping", "backend.scope", "backend.release", "readiness"]);
  });

  it("installs nothing on a host that ends the user's processes at logout and won't let the user linger", async () => {
    const host = linuxHost({
      facts: factsOutput({ login: ENDS_AT_LOGOUT }),
      lingering: () => success("Could not enable linger: Access denied\u001b[2J\nLinger=no\n"),
    });
    const { run, profiles } = machine(host);

    const error = await refusal(run());

    expect(error.code).toBe("backend_install_lingering_refused");
    expect(error.message).toBe(
      "that host ends this user's processes at logout, and only an administrator can let them keep running there: " +
        "run sudo loginctl enable-linger $USER on that host once, then try again. " +
        "Nothing was installed (Could not enable linger: Access denied [2J)",
    );
    expect(host.calls).toEqual(["facts", "lingering"]);
    expect(host.streamed).toEqual([]);
    expect(profiles()).toEqual(["other"]);
  });

  it("refuses to replace a newer release unless a downgrade is allowed, which its activation then allows", async () => {
    const newer = factsOutput({ installed: json({ schemaVersion: 1, packageVersion: "0.2.90" }) });
    const refused = machine(linuxHost({ facts: newer }));
    const allowedHost = linuxHost({ facts: newer });
    const allowed = machine(allowedHost, { allowDowngrade: true });
    const currentHost = linuxHost();

    const error = await refusal(refused.run());
    const report = await allowed.run();
    await machine(currentHost).run();

    expect(error.code).toBe("backend_install_downgrade_refused");
    expect(error.message).toContain("Dure 0.2.90, newer than this computer's 0.2.88; pass --allow-downgrade");
    expect(refused.requests).toEqual([]);
    expect(report.previousRelease).toBe("0.2.90");
    expect(formatBackendInstallReport(report)).toContain("(it had 0.2.90)");
    expect(allowedHost.downgrades).toEqual([true]);
    expect(currentHost.downgrades).toEqual([false]);
  });

  it("puts the previous commands back when activation fails, and pins nothing", async () => {
    const host = linuxHost({
      install: () => ({
        kind: "nonzero",
        code: 1,
        stdout: Buffer.from(
          `${STEP} extract\n${STEP} backup\n${STEP} install\n${json({ buildId: BUILD_ID, installRoot: INSTALL_ROOT })}\n${STEP} activate\nlocal_backend_root_unsafe\u001b[0m\n`,
        ),
      }),
    });
    const { run, profiles, hostLinks } = machine(host);

    const error = await refusal(run());

    expect(error.code).toBe("backend_install_host_failed");
    expect(error.message).toContain("activate step: local_backend_root_unsafe[0m");
    expect(error.message).toContain("The host's previous Dure commands were restored.");
    expect(host.calls).toEqual(["facts", "install", "rollback"]);
    expect(profiles()).toEqual(["other"]);
    expect(hostLinks()).toBeNull();
  });

  it("does not roll back a failure before anything was replaced", async () => {
    const host = linuxHost({
      install: () => ({ kind: "nonzero", code: 2, stdout: Buffer.from(`${STEP} extract\ngzip: stdin: not in gzip format\n`) }),
    });
    const { run } = machine(host);

    const error = await refusal(run());

    expect(error.message).toContain("extract step: gzip: stdin: not in gzip format");
    expect(host.calls).toEqual(["facts", "install"]);
  });

  it("fails and rolls back when activation joined a backend of another build", async () => {
    const other = `${INSTALL_ROOT}/versions/0.2.90+0123456789abcdef/bin/dure-control-plane`;
    const host = linuxHost({ install: () => success(installOutput({ running: other })) });
    const { run, profiles } = machine(host);

    const error = await refusal(run());

    expect(error.code).toBe("backend_install_backend_mismatch");
    expect(error.message).toContain(`${other} runs instead of ${BUILD_ID}`);
    expect(host.calls).toEqual(["facts", "install", "rollback"]);
    expect(profiles()).toEqual(["other"]);
  });

  it("keeps the pinned install when the connection ends while preparing the host", async () => {
    const host = linuxHost({ readiness: () => ({ kind: "timeout", stdout: Buffer.from(`${STEP} prepare\n`) }) });
    const { run, profiles } = machine(host);

    const report = await run();

    expect(report.readiness).toEqual({ checked: false, missing: [], incomplete: "timeout" });
    expect(formatBackendInstallReport(report)).toContain("Run dure backend install again to finish.");
    expect(profiles()).toEqual(["other", "vm-1"]);
  });

  it("streams nothing once the app stops trusting the host's key after the host was read", async () => {
    const host = linuxHost();
    const { run, profiles } = machine(host, {
      lookupHost: async () => (host.calls.includes("facts") ? UNTRUSTED : TRUSTED),
    });

    const error = await refusal(run());

    expect(error.code).toBe("backend_profiles_add_host_key_unknown");
    expect(error.message).toContain("Dure stopped trusting its key.");
    expect(host.calls).toEqual(["facts"]);
    expect(host.streamed).toEqual([]);
    expect(profiles()).toEqual(["other"]);
  });

  it("restores nothing over a key the app stopped trusting during the install", async () => {
    const host = linuxHost({
      install: () => ({
        kind: "nonzero",
        code: 1,
        stdout: Buffer.from(`${STEP} extract\n${STEP} backup\n${STEP} install\n${STEP} activate\nfailed\n`),
      }),
    });
    const { run, profiles } = machine(host, {
      lookupHost: async () => (host.calls.includes("install") ? UNTRUSTED : TRUSTED),
    });

    const error = await refusal(run());

    expect(error.code).toBe("backend_install_host_failed");
    expect(error.message).toContain(
      "Restoring the host's previous Dure commands was not tried (backend_profiles_add_host_key_unknown); " +
        "run dure backend activate there.",
    );
    expect(host.calls).toEqual(["facts", "install"]);
    expect(profiles()).toEqual(["other"]);
  });

  it("keeps the pinned install, unchecked, when the app stops trusting the key after the pin", async () => {
    const host = linuxHost();
    const { run, profiles } = machine(host, {
      lookupHost: async () => (profiles().includes("vm-1") ? UNTRUSTED : TRUSTED),
    });

    const report = await run();

    expect(host.calls).toEqual(["facts", "install", "descriptor", "ping", "backend.scope", "backend.release"]);
    expect(report.readiness).toEqual({
      checked: false,
      missing: [],
      incomplete: "backend_profiles_add_host_key_unknown",
    });
    expect(profiles()).toEqual(["other", "vm-1"]);
  });

  it("explains a refused Auto login instead of asking for the same install again", async () => {
    const sshExchange = async () => ({ kind: "nonzero", code: 255, loginDenied: true });
    const error = await refusal(machine({ sshExchange }).run());
    expect(error.code).toBe("backend_install_ssh_failed");
    expect(error.message).toMatch(/default keys in ~\/.ssh.*Key file.*ssh-add/);
    expect(error.message).not.toContain("run the command again");
  });

  it("reports which case a refused login was, for the app to word", async () => {
    const sshExchange = async () => ({ kind: "nonzero", code: 255, loginDenied: true });
    const error = await refusal(machine({ sshExchange }).run());
    expect(backendInstallErrorReport(error).error.login.reason).toMatch(/^(noKeyAccepted|noAgent|agentUnreachable)$/);
    const silent = await refusal(machine({ sshExchange: async () => ({ kind: "timeout" }) }).run());
    expect(backendInstallErrorReport(silent).error).not.toHaveProperty("login");
  });

  it("says that the server shows another key, which the same install would meet again", async () => {
    const sshExchange = async () => ({ kind: "nonzero", code: 255, serverKeyRefused: true });
    const error = await refusal(machine({ sshExchange }).run());
    expect(error.code).toBe("backend_install_ssh_failed");
    expect(error.message).toMatch(/server's key isn't the one Dure trusts.*Check the server's key in Dure\./);
    expect(error.message).not.toContain("connection to that SSH host failed");
    expect(backendInstallErrorReport(error).error.serverKey).toBe("refused");
  });

  it("reports a connection that ended during the install without rolling back", async () => {
    const host = linuxHost({ install: () => ({ kind: "timeout", stdout: Buffer.from(`${STEP} extract\n`) }) });
    const { run } = machine(host);

    const error = await refusal(run());

    expect(error.code).toBe("backend_install_ssh_failed");
    expect(host.calls).toEqual(["facts", "install"]);
  });

  describe("a package the host downloads itself (#3290)", () => {
    const URL_OF_PAYLOAD = `https://github.com/hebbianai/dure/releases/download/v${VERSION}/${PAYLOAD}`;
    const cacheOf = (home) => join(home, ".cache");
    /** What the CLI asked for by itself, by file name. */
    const askedHere = (requests) => requests.map((url) => url.split("/").at(-1));
    const NOTHING_BUT_THE_RECORD = [`v${VERSION}`, `${PAYLOAD}.sig`];

    /** What a host prints once it has `bytes`, up to where it waits for the answer. */
    const reportOf = (bytes, given = {}) => {
      const said = {
        size: bytes.length,
        sha256: createHash("sha256").update(bytes).digest("hex"),
        blake2b512: createHash("blake2b512").update(bytes).digest("hex"),
        head: bytes.subarray(0, 2).toString("hex"),
        trailer: bytes.subarray(-4).toString("hex"),
        ...given,
      };
      return `${STEP} lock\n${STEP} download\n${Object.entries(said).map(([key, value]) => `${key}=${value}\n`).join("")}${STEP} approve\n`;
    };

    /** A host that says it has the package, then does as it is answered;
     * `answers` keeps what it heard. */
    function downloadingHost(report, options) {
      const answers = [];
      const host = linuxHost({
        ...options,
        download: async ({ input, options: { onStdout }, token }) => {
          onStdout(Buffer.from(report));
          const chunks = [];
          for await (const chunk of input) chunks.push(chunk);
          const answer = Buffer.concat(chunks).toString("utf8");
          answers.push(answer === `${token}\n` ? "yes" : answer);
          return answer === `${token}\n`
            ? success(`${report}${installOutput()}`)
            : { kind: "nonzero", code: 1, stdout: Buffer.from(report) };
        },
      });
      return { ...host, answers };
    }

    it("installs it once its size, digest and signature match, without it crossing this computer", async () => {
      const host = downloadingHost(reportOf(bytes));
      const { run, requests, progress, profiles } = machine(host);

      const report = await run();

      expect(host.answers).toEqual(["yes"]);
      expect(host.downloads).toEqual([{ root: BACKEND_PAYLOAD_ROOT, allowDowngrade: false, url: URL_OF_PAYLOAD, size: bytes.length }]);
      expect(askedHere(requests)).toEqual(NOTHING_BUT_THE_RECORD);
      expect(host.streamed).toEqual([]);
      expect(host.calls).toEqual(["facts", "descriptor", "ping", "backend.scope", "backend.release", "readiness"]);
      expect(progress.slice(0, 2)).toEqual([
        { stage: "download", name: PAYLOAD, bytes: bytes.length, onHost: true },
        { stage: "install", name: PAYLOAD, bytes: bytes.length, downloadMs: expect.any(Number) },
      ]);
      expect(report.release).toEqual({
        version: VERSION, package: PAYLOAD, sha256: createHash("sha256").update(bytes).digest("hex"),
      });
      expect(profiles()).toEqual(["other", "vm-1"]);
    });

    it.each([
      ["another size", { size: bytes.length + 1 }, "release_asset_mismatch"],
      ["another SHA-256", { sha256: "0".repeat(64) }, "release_asset_mismatch"],
      ["no SHA-256", { sha256: "" }, "release_asset_mismatch"],
      ["another BLAKE2b-512", { blake2b512: "0".repeat(128) }, "release_signature_invalid"],
      ["no BLAKE2b-512", { blake2b512: "" }, "release_signature_invalid"],
    ])("stops, and never sends its own copy, when the host reports %s", async (_name, wrong, code) => {
      const host = downloadingHost(reportOf(bytes, wrong));
      const { run, requests, profiles } = machine(host);

      const error = await refusal(run());

      expect(error.code).toBe(code);
      expect(error.message).toContain("nothing was installed");
      expect(host.answers).toEqual([""]);
      expect(askedHere(requests)).toEqual(NOTHING_BUT_THE_RECORD);
      expect(host.streamed).toEqual([]);
      expect(host.calls).toEqual(["facts"]);
      expect(profiles()).toEqual(["other"]);
    });

    it("takes the room it needs from the host's own copy, and asks for lingering, before it says yes", async () => {
      const full = downloadingHost(reportOf(bytes), { facts: factsOutput({ freeKiB: String(2 * PAYLOAD_KIB + 64 * 1024 - 1) }) });
      const refusing = downloadingHost(reportOf(bytes), {
        facts: factsOutput({ login: ENDS_AT_LOGOUT }),
        lingering: () => success("Linger=no\n"),
      });

      expect((await refusal(machine(full).run())).code).toBe("backend_install_disk_insufficient");
      expect(full.answers).toEqual([""]);
      expect((await refusal(machine(refusing).run())).code).toBe("backend_install_lingering_refused");
      expect(refusing.answers).toEqual([""]);
      expect(refusing.calls).toEqual(["facts", "lingering"]);
    });

    it("downloads nothing there when even the package has no room", async () => {
      const host = downloadingHost(reportOf(bytes), { facts: factsOutput({ freeKiB: "1000" }) });

      expect((await refusal(machine(host).run())).code).toBe("backend_install_disk_insufficient");

      expect(host.downloads).toEqual([]);
    });

    it("sends the package from here when the host can't download it, and says what the host said", async () => {
      const host = linuxHost({ download: () => cannotDownload("curl: (6) Could not resolve host\u001b[2J") });
      const { run, progress } = machine(host);

      await run();

      expect(host.streamed).toEqual([bytes]);
      expect(progress.slice(0, 3)).toEqual([
        { stage: "download", name: PAYLOAD, bytes: bytes.length, onHost: true },
        { stage: "download", name: PAYLOAD, bytes: bytes.length, hostSaid: "curl: (6) Could not resolve host [2J" },
        { stage: "install", name: PAYLOAD, bytes: bytes.length, downloadMs: expect.any(Number) },
      ]);
    });

    it.each([
      ["a connection that failed", { kind: "timeout", stdout: Buffer.from(`${STEP} lock\n${STEP} download\n`) }, "backend_install_ssh_failed"],
      ["another computer's install", { kind: "nonzero", code: 75, stdout: Buffer.from(`${STEP} lock\n`) }, "backend_install_host_busy"],
      ["a script that ended otherwise", { kind: "nonzero", code: 1, stdout: Buffer.from(`${STEP} lock\n${STEP} download\n`) }, "backend_install_host_failed"],
      ["an answer that skipped the question", success(installOutput()), "backend_install_host_failed"],
    ])("does not take %s for a host that can't download", async (_name, exchange, code) => {
      const host = linuxHost({ download: () => exchange });
      const { run } = machine(host);

      expect((await refusal(run())).code).toBe(code);

      expect(host.streamed).toEqual([]);
      expect(host.calls).toEqual(["facts"]);
    });

    it("rolls back an activation that failed after the yes, by the run it named", async () => {
      const failing = linuxHost({
        download: async ({ input, options: { onStdout } }) => {
          onStdout(Buffer.from(reportOf(bytes)));
          for await (const _ of input);
          return { kind: "nonzero", code: 1, stdout: Buffer.from(`${reportOf(bytes)}${STEP} install\n${STEP} activate\nfailed\n`) };
        },
      });

      const error = await refusal(machine(failing).run());

      expect(error.message).toContain("activate step: failed The host's previous Dure commands were restored.");
      expect(failing.calls).toEqual(["facts", "rollback"]);
    });

    // The script itself and this computer's curl, against a server here in
    // GitHub's place.
    describe.skipIf(process.platform !== "linux")("under a real shell", () => {
      const REDIRECTED = "https://release-assets.githubusercontent.com/package?signed=a%2Fb&more=1";
      const closing = [];
      afterEach(async () => {
        for (const close of closing.splice(0)) await close();
      });

      /** This computer's shells that a Linux host can have as its /bin/sh. */
      const SHELLS = ["dash", "bash", "busybox"].flatMap((name) => {
        const path = ["/usr/bin", "/bin"].map((folder) => join(folder, name)).find((file) => existsSync(file));
        return path === undefined ? [] : [[name, path]];
      });
      /** `command` as a host runs it whose /bin/sh is `shell`, which goes by
       * the name it is started with. */
      const under = (shell, command) => {
        if (shell === "/bin/sh") return command;
        const named = join(scratch("dure-backend-install-shell-"), "sh");
        symlinkSync(shell, named);
        return command.replace(/^\/bin\/sh/, named);
      };

      /** The processes of the script that runs in `home`, each with the files
       * it has open, from the environment they inherit. */
      const processesOf = (home) => readdirSync("/proc").filter((name) => /^\d+$/.test(name)).flatMap((pid) => {
        try {
          if (!readFileSync(`/proc/${pid}/environ`, "utf8").split("\0").includes(`HOME=${home}`)) return [];
          const open = readdirSync(`/proc/${pid}/fd`).map((fd) => readlinkSync(`/proc/${pid}/fd/${fd}`));
          return [{ command: readFileSync(`/proc/${pid}/cmdline`, "utf8").split("\0"), open }];
        } catch {
          return []; // It ended meanwhile.
        }
      });

      /** A home that has an older Dure, on a host whose curl reaches a server
       * that `serve(response, request)` answers for the package, after GitHub's
       * redirect. `environment` replaces the login's, `shell` its /bin/sh, and
       * `login` runs before the command. */
      async function realHost({ serve, redirect = REDIRECTED, environment, shell = "/bin/sh", login = "" } = {}) {
        const root = scratch("dure-backend-install-download-");
        const home = hostHome(root);
        const payload = packageData(root);
        const installRoot = homeWithOldInstall(home);
        const served = [];
        const stagingModes = [];
        const server = await packageServer(root, home, (request, response) => {
          served.push(`https://${request.headers.host}${request.url}`);
          if (served.at(-1) === URL_OF_PAYLOAD) {
            response.writeHead(302, { Location: redirect }).end();
            return;
          }
          for (const name of readdirSync(cacheOf(home)).filter((name) => /\.[A-Za-z0-9]{6}$/.test(name))) {
            stagingModes.push(statSync(join(cacheOf(home), name)).mode & 0o777);
          }
          (serve ?? (() => response.end(payload)))(response, payload);
        });
        closing.push(server.close);
        const ended = [];
        const host = linuxHost({
          download: async ({ command, input, options }) => {
            const exchange = await exchangeSshBackendRequest(["/bin/sh", "-c", `${login}${under(shell, command)}`], input, {
              ...options,
              spawnProcess: (file, args, given) =>
                spawn(file, args, { ...given, env: environment?.(home, server.environment) ?? server.environment }),
            });
            ended.push(exchange);
            return exchange;
          },
        });
        return {
          ...host, home, environment: server.environment, payload, served, stagingModes, ended,
          release: { bytes: payload, name: PAYLOAD },
          /** The older Dure is still the one there, and nothing is left of the run. */
          untouched: () => {
            expect(readlinkSync(join(installRoot, "current"))).toBe("versions/old");
            expect(readdirSync(join(installRoot, "versions"))).toEqual(["old"]);
            expect(readdirSync(cacheOf(home))).toEqual(["dure-backend-install.lock"]);
          },
        };
      }

      it("installs the file it downloaded once, from a folder only its user can read", async () => {
        const host = await realHost();
        const { run, requests } = machine(host, { release: host.release });

        const report = await run();

        expect(report.cli.buildId).toBe("new");
        expect(host.served).toEqual([URL_OF_PAYLOAD, REDIRECTED]);
        expect(host.stagingModes).toEqual([0o700]);
        expect(askedHere(requests)).toEqual(NOTHING_BUT_THE_RECORD);
        expect(host.streamed).toEqual([]);
        expect(readlinkSync(join(host.home, ".local/share/hebbian-ide-cli/current"))).toBe("versions/new");
        expect(readdirSync(cacheOf(host.home)).sort()).toEqual(["dure-backend-install-rollback", "dure-backend-install.lock"]);
      });

      const oneWrongByte = (response, payload) => {
        const wrong = Buffer.from(payload);
        wrong[wrong.length >> 1] ^= 1;
        response.end(wrong);
      };
      it.each([
        ["one wrong byte", oneWrongByte, {}, "release_asset_mismatch"],
        ["a byte too few", (response, payload) => response.end(payload.subarray(1)), {}, "release_asset_mismatch"],
        ["a byte too many", (response, payload) => response.end(Buffer.concat([payload, Buffer.from("x")])), {}, "release_asset_mismatch"],
        ["bytes without end", (response) => {
          const more = () => { while (response.writable && response.write(Buffer.alloc(64 * 1024))); };
          response.on("drain", more);
          more();
        }, {}, "release_asset_mismatch"],
        ["a signature by another key", undefined, { signer: releaseKey().signFor }, "release_signature_invalid"],
        ["a signature for another file", undefined, "another file", "release_signature_invalid"],
      ])("stops at %s and leaves the backend there untouched", async (_name, serve, options, code) => {
        const host = await realHost({ serve });
        const { key, signFor } = releaseKey();
        const { run, requests, profiles } = machine(host, {
          release: host.release,
          ...(options === "another file"
            ? { publicKey: key, signer: (signed) => signFor(signed, `Dure_backend_${VERSION}_linux_aarch64.tar.gz`) }
            : options),
        });

        const error = await refusal(run());

        expect(error.code).toBe(code);
        expect(error.message).toContain("nothing was installed");
        // It downloaded, was not told to go on, and nothing was sent instead.
        expect(host.ended[0].stdout.toString("utf8")).toMatch(/step approve\n$/);
        expect(host.served).toHaveLength(2);
        expect(askedHere(requests)).toEqual(NOTHING_BUT_THE_RECORD);
        expect(host.streamed).toEqual([]);
        expect(host.calls).toEqual(["facts"]);
        expect(profiles()).toEqual(["other"]);
        host.untouched();
      });

      /** Runs the install on a host that can't download, which sends the
       * package from here, and gives back what the host said. */
      async function sentFromHere(host) {
        const { run, progress } = machine(host, { release: host.release });
        await run();
        expect(host.streamed).toEqual([host.payload]);
        expect(host.ended[0]).toMatchObject({ kind: "nonzero", code: 76 });
        host.untouched();
        return progress.find((event) => event.hostSaid !== undefined).hostSaid;
      }

      it("follows no redirect to plain HTTP, and sends the package from here", async () => {
        let reached = 0;
        const plain = createServer((_request, response) => { reached += 1; response.end("plain"); });
        await new Promise((resolve) => plain.listen(0, "127.0.0.1", resolve));
        closing.push(() => new Promise((resolve) => plain.close(resolve)));
        const host = await realHost({ redirect: `http://127.0.0.1:${plain.address().port}/package` });

        expect(await sentFromHere(host)).toMatch(/^curl: \(1\) .*http/i);

        expect(reached).toBe(0);
        expect(host.served).toEqual([URL_OF_PAYLOAD]);
      });

      it("sends the package from here when the host has no network", async () => {
        const host = await realHost();
        const curl = join(host.home, "bin", "curl");
        writeFileSync(curl, readFileSync(curl, "utf8").replaceAll(/127\.0\.0\.1:\d+/g, "127.0.0.1:1"));

        expect(await sentFromHere(host)).toMatch(/^curl: \(7\) /);

        expect(host.served).toEqual([]);
      });

      it("sends the package from here when the address refuses it, or the transfer breaks off", async () => {
        const refused = await realHost({ serve: (response) => response.writeHead(403).end("no") });
        const broken = await realHost({
          serve: (response, payload) => {
            response.writeHead(200, { "Content-Length": payload.length });
            response.write(payload.subarray(0, 100), () => response.destroy());
          },
        });

        expect(await sentFromHere(refused)).toContain("403");
        expect(await sentFromHere(broken)).toMatch(/^curl: \(\d+\) /);
      });

      it("sends the package from here when the download runs out of time", async () => {
        const host = await realHost({ serve: () => {} });
        // The limits the script gives curl, in no time.
        const curl = join(host.home, "bin", "curl");
        writeFileSync(curl, `${readFileSync(curl, "utf8").trimEnd()} --max-time 1\n`);

        expect(await sentFromHere(host)).toMatch(/^curl: \(28\) /);
      });

      it.each(["curl", "sha256sum", "b2sum", "od"])("sends the package from here when the host has no %s", async (missing) => {
        const host = await realHost({
          environment: (home, given) => {
            const only = join(home, "..", "programs");
            mkdirSync(only);
            const programs = "sh cat cp flock mkdir mktemp rm head tail tr wc od sha256sum b2sum tar gzip curl".split(" ");
            for (const program of programs.filter((name) => name !== missing)) {
              const found = ["/usr/bin", "/bin"].map((folder) => join(folder, program)).find((path) => existsSync(path));
              symlinkSync(found ?? program, join(only, program));
            }
            return { ...given, PATH: only };
          },
        });

        expect(await sentFromHere(host)).toBe(`it has no ${missing}`);

        expect(host.served).toEqual([]);
      });

      it("keeps nothing when the connection ends while it downloads", async () => {
        let arrived;
        const waiting = new Promise((resolve) => { arrived = resolve; });
        const host = await realHost({ serve: (response, payload) => arrived(() => response.end(payload)) });
        const command = hostDownloadCommand("0".repeat(32), { root: BACKEND_PAYLOAD_ROOT, url: URL_OF_PAYLOAD, size: host.payload.length });
        const shell = spawn("/bin/sh", ["-c", command], { env: host.environment, stdio: ["pipe", "pipe", "ignore"] });
        const closed = new Promise((resolve) => shell.once("exit", resolve));
        const finish = await waiting;

        // As sshd leaves the command when the connection is gone.
        shell.stdin.destroy();
        shell.stdout.destroy();
        finish();

        expect(await closed).not.toBe(0);
        host.untouched();
      });

      it.each(SHELLS)("stops the download when the client is gone, and lets it try again at once, under %s", async (_name, shell) => {
        let arrived;
        const waiting = new Promise((resolve) => { arrived = resolve; });
        const slow = [];
        const host = await realHost({
          shell,
          // A little at a time and never all of it, the first time only.
          serve: (response, payload) => {
            if (slow.length > 0) return void response.end(payload);
            response.writeHead(200, { "Content-Length": payload.length });
            let sent = 0;
            slow.push(setInterval(() => {
              response.write(payload.subarray(sent, sent + 1));
              sent += 1;
              if (sent === 3) arrived();
            }, 50));
            return undefined;
          },
        });
        closing.push(() => clearInterval(slow[0]));
        const command = hostDownloadCommand("0".repeat(32), { root: BACKEND_PAYLOAD_ROOT, url: URL_OF_PAYLOAD, size: host.payload.length });
        const script = spawn("/bin/sh", ["-c", under(shell, command)], { env: host.environment, stdio: ["pipe", "pipe", "ignore"] });
        const closed = new Promise((resolve) => script.once("exit", resolve));
        await waiting;
        // What a client on Windows sends meanwhile (`keepAnswersComing`) isn't its end.
        script.stdin.write("\n\n");
        await new Promise((resolve) => setTimeout(resolve, 300));

        const running = processesOf(host.home);
        expect(running.some(({ command: [program] }) => /curl$/.test(program))).toBe(true);
        // Only the script itself holds the lock, nothing it started.
        const lock = realpathSync(join(cacheOf(host.home), "dure-backend-install.lock"));
        expect(running.filter(({ open }) => open.includes(lock))).toHaveLength(1);

        // As sshd leaves the command when the connection is gone.
        const left = performance.now();
        script.stdin.destroy();
        script.stdout.destroy();

        while (processesOf(host.home).length > 0 && performance.now() - left < 4_000) {
          await new Promise((resolve) => setTimeout(resolve, 20));
        }
        expect(performance.now() - left).toBeLessThan(4_000);
        expect(processesOf(host.home)).toEqual([]);
        expect(await closed).not.toBe(0);
        host.untouched();
        expect(spawnSync("flock", ["-n", lock, "true"]).status).toBe(0);

        expect((await machine(host, { release: host.release }).run()).cli.buildId).toBe("new");
        expect(host.streamed).toEqual([]);
      });

      it.each(SHELLS)("leaves nothing running that could take the client's answer, under %s", async (_name, shell) => {
        const host = await realHost();
        const command = under(shell, hostDownloadCommand("0".repeat(32), { root: BACKEND_PAYLOAD_ROOT, url: URL_OF_PAYLOAD, size: host.payload.length }));
        const script = spawn("/bin/sh", ["-c", command], { env: host.environment, stdio: ["pipe", "pipe", "ignore"] });
        const closed = new Promise((resolve) => script.once("exit", resolve));
        let said = "";
        for await (const chunk of script.stdout.iterator({ destroyOnReturn: false })) {
          said += chunk;
          if (said.endsWith("step approve\n")) break;
        }

        // The script's own shell alone: whatever it forked goes by its name too.
        const [named] = command.split(" ", 1);
        expect(processesOf(host.home).filter(({ command: [program] }) => program === named)).toHaveLength(1);

        script.stdin.end("no\n");
        expect(await closed).not.toBe(0);
        host.untouched();
      });

      it.each(SHELLS)("takes the client's answer after its empty lines, and only the right one, under %s", async (_name, shell) => {
        for (const [answer, goesOn] of [["0".repeat(32), true], ["1".repeat(32), false]]) {
          const host = await realHost();
          const command = under(shell, hostDownloadCommand("0".repeat(32), { root: BACKEND_PAYLOAD_ROOT, url: URL_OF_PAYLOAD, size: host.payload.length }));
          const script = spawn("/bin/sh", ["-c", command], { env: host.environment, stdio: ["pipe", "pipe", "ignore"] });
          let said = "";
          script.stdout.on("data", (chunk) => {
            if (!said.includes("step approve\n") && `${said}${chunk}`.includes("step approve\n")) script.stdin.end(`\n\n${answer}\n`);
            said += chunk;
          });
          script.stdin.write("\n");
          await new Promise((resolve) => script.once("close", resolve));
          expect(said.includes("step extract\n")).toBe(goesOn);
        }
      });

      /** Runs the install on a host whose download fails for its own reason,
       * which no copy from here would help, and gives back what it says. */
      async function failsThere(host) {
        const { run, requests, profiles } = machine(host, { release: host.release });
        const error = await refusal(run());
        expect(error.code).toBe("backend_install_host_failed");
        expect(askedHere(requests)).toEqual(NOTHING_BUT_THE_RECORD);
        expect(host.streamed).toEqual([]);
        expect(host.calls).toEqual(["facts"]);
        expect(profiles()).toEqual(["other"]);
        host.untouched();
        return error.message;
      }

      it.each(SHELLS)("fails, and sends nothing, when the host can't keep the file, under %s", async (_name, shell) => {
        const host = await realHost({
          shell,
          // No file grows past a few blocks, and the write says so.
          login: 'trap "" XFSZ; ulimit -f 8; ',
          serve: (response) => response.end(Buffer.alloc(64 * 1024)),
        });
        host.release = { ...host.release, bytes: Buffer.alloc(64 * 1024) };

        expect(await failsThere(host)).toMatch(/download step: .*it could not keep the package/s);
      });

      // A busybox can prefer its own sha256sum, which doesn't fail; it has no b2sum.
      it.each([["sha256sum", "sh", "/bin/sh"], ...SHELLS.map((shell) => ["b2sum", ...shell])])(
        "fails, and sends nothing, when the host's %s fails, under %s",
        async (program, _name, shell) => {
          const host = await realHost({ shell });
          writeFileSync(join(host.home, "bin", program), "#!/bin/sh\nexit 1\n", { mode: 0o755 });

          expect(await failsThere(host)).toContain(`download step: its ${program} failed`);
        },
      );
    });
  });
});

describe("progress with --json", () => {
  it("is one JSON line per stage, the package named while it downloads", () => {
    expect(backendSetupProgress({ stage: "download", name: PAYLOAD })).toEqual({
      schemaVersion: 1,
      kind: "dure.backend.install.progress",
      stage: "download",
      name: PAYLOAD,
    });
    expect(JSON.stringify(backendSetupProgress({ stage: "check" }))).toBe(
      '{"schemaVersion":1,"kind":"dure.backend.install.progress","stage":"check"}',
    );
  });

  it("names the package's size, and once it installs how long the download took", () => {
    expect(backendSetupProgress({ stage: "install", name: PAYLOAD, bytes: 101_693_709, downloadMs: 56_500 })).toEqual({
      schemaVersion: 1, kind: "dure.backend.install.progress", stage: "install", name: PAYLOAD,
      bytes: 101_693_709, downloadMs: 56_500,
    });
  });
});

describe("progress lines (#3099)", () => {
  it("names the package's size while it downloads", () => {
    expect(backendSetupProgressText({ stage: "download", name: PAYLOAD, bytes: 101_693_709 }))
      .toBe(`Downloading and verifying ${PAYLOAD} (101.7 MB)…`);
    // A package whose size the release did not give is named alone.
    expect(backendSetupProgressText({ stage: "download", name: PAYLOAD })).toBe(`Downloading and verifying ${PAYLOAD}…`);
  });

  it("says when the host downloads it, and why it is downloaded here instead (#3290)", () => {
    const named = { stage: "download", name: PAYLOAD, bytes: 101_693_709 };
    expect(backendSetupProgressText({ ...named, onHost: true })).toBe(`Downloading ${PAYLOAD} (101.7 MB) on the host…`);
    expect(backendSetupProgressText({ ...named, hostSaid: "it has no curl" })).toBe(
      `The host can't download it itself (it has no curl). Downloading and verifying ${PAYLOAD} (101.7 MB) here…`,
    );
    expect(backendSetupProgress({ ...named, onHost: true })).toMatchObject({ ...named, onHost: true });
    expect(backendSetupProgress({ ...named, hostSaid: "it has no curl" })).toMatchObject({ ...named, hostSaid: "it has no curl" });
  });

  it.each([
    [1_500, "1.5 s (67.8 MB/s)"],
    [56_500, "57 s (1.8 MB/s)"],
    [112_000, "1 min 52 s (0.9 MB/s)"],
  ])("says the download took %i ms before the install begins", (downloadMs, said) => {
    expect(backendSetupProgressText({ stage: "install", name: PAYLOAD, bytes: 101_693_709, downloadMs }))
      .toBe(`Downloaded 101.7 MB in ${said}. Installing it on the host and starting its backend…`);
  });

  it("says only the install when it was not told the download", () => {
    expect(backendSetupProgressText({ stage: "install", name: PAYLOAD }))
      .toBe("Installing it on the host and starting its backend…");
  });
});

const OLD_GENERATION = "local-v1-ffffffffffffffffffffffffffffffff";
const PINNED_KEY = "[vm.example.test]:22 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIpinned\n";

/** A computer whose profile vm-1 pins, with its own known_hosts file, the
 * backend the host ran before; with `link`, the profile is that Host's
 * backend, and its link holds `link`. */
function computer({ profile = {}, link } = {}) {
  const root = scratch("dure-backend-update-");
  const material = join(root, "backend-ssh");
  mkdirSync(material, { mode: 0o700 });
  const knownHostsPath = join(material, "vm-1.known_hosts");
  writeFileSync(knownHostsPath, PINNED_KEY, { mode: 0o600 });
  writeFileSync(
    join(root, "backend-ssh-references.json"),
    `${json({
      schemaVersion: 1,
      kind: "dure.backend_ssh_references",
      references: [{ reference: "known-hosts-profile:vm-1", kind: "known_hosts_file", path: knownHostsPath }],
    })}\n`,
    { mode: 0o600 },
  );
  const pinned = {
    ...sshBackendProfile({
      id: "vm-1",
      host: "vm.example.test",
      backendId: "dure-local",
      generation: OLD_GENERATION,
      capabilities: ["backend.transport.ssh_gateway", "projects.list"],
    }),
    ...profile,
  };
  if (!profile.transport) {
    pinned.transport = { ...pinned.transport, endpoint: { kind: "unix_socket", path: socketPath(OLD_GENERATION) } };
  }
  writeFileSync(
    join(root, "backend-profiles.json"),
    `${json({
      schemaVersion: 1,
      kind: BACKEND_PROFILES_KIND,
      profiles: [sshBackendProfile({ id: "other", defaultProfile: true }), pinned],
    })}\n`,
    { mode: 0o600 },
  );
  if (link !== undefined) {
    writeFileSync(
      join(root, "backend-hosts.json"),
      `${json({ schemaVersion: 1, kind: "dure.backend_hosts", links: [{ profileId: "vm-1", hostId: "vm-host", ...link }] })}\n`,
      { mode: 0o600 },
    );
  }
  const environment = { DURE_HOME: root };
  return {
    environment,
    knownHostsPath,
    link: () => JSON.parse(readFileSync(join(root, "backend-hosts.json"), "utf8")).links[0],
    profile: (id = "vm-1") =>
      loadBackendProfiles({ environment }).profiles.find((candidate) => candidate.id === id),
  };
}

describe("dure backend check", () => {
  function checker(host, { bytes = payloadArchive(), ranges = true, name = PAYLOAD } = {}) {
    const root = scratch("dure-backend-install-check-");
    writeFileSync(
      join(root, "backend-profiles.json"),
      `${json({
        schemaVersion: 1,
        kind: BACKEND_PROFILES_KIND,
        profiles: [sshBackendProfile({ id: "other", defaultProfile: true })],
      })}\n`,
      { mode: 0o600 },
    );
    const environment = { DURE_HOME: root };
    const server = releaseServer({ bytes, signature: "unused", ranges, name });
    const requests = [];
    return {
      server,
      requests,
      entries: () => readdirSync(root).sort(),
      run: () =>
        checkSshBackendInstall(
          { profileId: "vm-1", hostId: HOST.id },
          {
            environment,
            loadCatalog: async () => loadBackendProfiles({ environment }),
            lookupHost: async () => ({ ...HOST, trust: { state: "trusted", keys: [TRUSTED_KEY] } }),
            sshExchange: host.sshExchange,
            packageVersion: VERSION,
            fetchImpl: async (url, init) => {
              requests.push(url);
              return server.fetchImpl(url, init);
            },
          },
        ),
    };
  }

  it("reads the host and the payload's first two bytes and last four, and says the room the install needs", async () => {
    const host = linuxHost();
    const bytes = payloadArchive();
    const { run, server, requests, entries } = checker(host, { bytes });
    const before = entries();

    const report = await run();

    expect(report).toEqual({
      schemaVersion: 1,
      apiVersion: "dure.backend-install/v1",
      kind: "dure.backend.install.check",
      hostId: HOST.id,
      hostName: HOST.name,
      release: { version: VERSION, package: PAYLOAD },
      space: { neededBytes: (2 * PAYLOAD_KIB + 64 * 1024) * 1024, freeBytes: 50000000 * 1024 },
      stopsAtLogout: false,
      refusal: null,
    });
    // Nothing on the host changed, and nothing here was written.
    expect(host.calls).toEqual(["facts"]);
    expect(entries()).toEqual(before);
    // Only the payload's gzip magic and trailer were asked for, never the payload whole.
    expect(server.ranged).toEqual(["bytes=0-1", `bytes=${bytes.length - 4}-${bytes.length - 1}`]);
    expect(requests.filter((url) => url.endsWith(".sig"))).toEqual([]);
    expect(formatBackendInstallCheckReport(report)).toBe(
      `Dure ${VERSION} can be installed on SSH host ${HOST.name} (${HOST.id})\n  needs 66 MB there; 48829 MB free`,
    );
  });

  it("says the install will ask a host that ends the user's processes at logout to let the user linger, and asks nothing", async () => {
    const host = linuxHost({ facts: factsOutput({ login: ENDS_AT_LOGOUT }) });
    const { run } = checker(host);

    const report = await run();

    expect(report).toMatchObject({ stopsAtLogout: true, refusal: null });
    expect(host.calls).toEqual(["facts"]);
    expect(formatBackendInstallCheckReport(report).split("\n")).toEqual([
      `Dure ${VERSION} can be installed on SSH host ${HOST.name} (${HOST.id})`,
      "  needs 66 MB there; 48829 MB free",
      "  that host ends this user's processes at logout: the install first asks it to let this user linger, " +
        "which some hosts leave to an administrator (sudo loginctl enable-linger $USER)",
    ]);
  });

  it("fails as a failed download when the server sends the whole payload, not the range", async () => {
    const { run } = checker(linuxHost(), { ranges: false });
    const error = await refusal(run());
    expect(error.code).toBe("release_download_failed");
    expect(error.message).toContain("the server sent the whole asset, not the byte range asked for");
  });

  it("reads an older release's package head, and its installed size by the rule it always had", async () => {
    const { run, server } = checker(linuxHost(), { bytes: debPackage(randomBytes(200 * 1024)), name: DEB });

    const report = await run();

    expect(report.release).toEqual({ version: VERSION, package: DEB });
    expect(report.space.neededBytes).toBe(2 * INSTALLED_KIB * 1024);
    expect(server.ranged).toEqual(["bytes=0-65535"]);
  });

  it("reads further in an older release's package when its control member ends past the first bytes", async () => {
    const bytes = debPackage(randomBytes(200 * 1024), { installedSizeKiB: 584 * 1024, md5sumsBytes: 100 * 1024 });
    const { run, server } = checker(linuxHost(), { bytes, name: DEB });

    const report = await run();

    expect(report.space.neededBytes).toBe(2 * 584 * 1024 * 1024);
    expect(server.ranged).toHaveLength(2);
    expect(server.ranged[1]).toMatch(/^bytes=0-1\d{5}$/);
  });

  it("makes the install's refusals before reading the release", async () => {
    for (const [facts, code] of [
      [factsOutput({ system: "Darwin", machine: "arm64" }), "backend_install_host_is_mac"],
      [factsOutput({ libc: "musl libc (x86_64)" }), "backend_install_libc_unsupported"],
      [
        factsOutput({ installed: json({ schemaVersion: 1, packageVersion: "0.2.90" }) }),
        "backend_install_downgrade_refused",
      ],
    ]) {
      const { run, requests } = checker(linuxHost({ facts }));

      const report = await run();

      expect(report.refusal?.code, code).toBe(code);
      expect(report.space).toBeNull();
      expect(requests).toEqual([]);
    }
  });

  it("says how much room is missing, with the numbers, by the install's own rule", async () => {
    const host = linuxHost({ facts: factsOutput({ freeKiB: String(PAYLOAD_KIB) }) });
    const { run } = checker(host);

    const report = await run();

    expect(report.space).toEqual({
      neededBytes: (2 * PAYLOAD_KIB + 64 * 1024) * 1024,
      freeBytes: PAYLOAD_KIB * 1024,
    });
    expect(report.refusal.code).toBe("backend_install_disk_insufficient");
    expect(report.refusal.message).toContain("installing needs 66 MB");
    expect(formatBackendInstallCheckReport(report).split("\n")[0]).toBe(
      `Dure ${VERSION} can't be installed on SSH host ${HOST.name} (${HOST.id}): ${report.refusal.message}`,
    );
  });

  it("reports a payload that is not gzip as unreadable, and a missing one as missing", async () => {
    for (const bytes of [Buffer.alloc(10, 1), Buffer.alloc(70 * 1024, 1)]) {
      const unreadable = checker(linuxHost(), { bytes });
      const error = await refusal(unreadable.run());
      expect(error.code).toBe("backend_install_package_unreadable");
      expect(error.message).toContain("not a gzip archive");
    }

    const missing = checker(linuxHost());
    missing.server.fetchImpl = async () => Response.json({ draft: false, assets: [] });
    const lookup = await refusal(
      checkSshBackendInstall(
        { profileId: "vm-1", hostId: HOST.id },
        {
          environment: { DURE_HOME: scratch("dure-backend-install-check-") },
          loadCatalog: async () => ({ profiles: [] }),
          lookupHost: async () => ({ ...HOST, trust: { state: "trusted", keys: [TRUSTED_KEY] } }),
          sshExchange: linuxHost().sshExchange,
          packageVersion: VERSION,
          fetchImpl: async () => Response.json({ draft: false, assets: [] }),
        },
      ),
    );
    expect(lookup.code).toBe("release_asset_missing");
  });

  it("reports a connection that drops while it reads the payload as a failed download", async () => {
    const { run, server } = checker(linuxHost());
    const fetchImpl = server.fetchImpl;
    server.fetchImpl = async (url, init) => {
      if (!url.endsWith(PAYLOAD)) return fetchImpl(url, init);
      const body = new ReadableStream({
        start(controller) {
          controller.enqueue(new Uint8Array(1));
          controller.error(new TypeError("terminated"));
        },
      });
      return new Response(body, { status: 206 });
    };

    expect((await refusal(run())).code).toBe("release_download_failed");
  });

  it("takes a range only from the bytes it asked for, of the asset the release recorded", async () => {
    for (const served of [
      (start, end, size) => `bytes ${start + 2}-${end + 2}/${size}`,
      // The same bytes of another asset, as when the release's was replaced meanwhile.
      (start, end, size) => `bytes ${start}-${end}/${size + 1}`,
    ]) {
      const { run, server } = checker(linuxHost());
      const fetchImpl = server.fetchImpl;
      server.fetchImpl = async (url, init) => {
        const response = await fetchImpl(url, init);
        const range = /^bytes (\d+)-(\d+)\/(\d+)$/.exec(response.headers.get("content-range") ?? "");
        if (range === null) return response;
        const [start, end, size] = range.slice(1).map(Number);
        return new Response(await response.arrayBuffer(), {
          status: 206,
          headers: { "Content-Range": served(start, end, size) },
        });
      };

      expect((await refusal(run())).code).toBe("release_download_failed");
    }
  });
});

describe("dure backend update", () => {
  const bytes = payloadArchive();

  /** `computer()`, with `run` updating the host a profile reaches, and the
   * stages it went through in `progress`. */
  function updater(host, options) {
    const machine = computer(options);
    const { key, signFor } = releaseKey();
    const server = releaseServer({ bytes, signature: signFor(bytes, PAYLOAD) });
    const progress = [];
    return {
      ...machine,
      progress,
      run: (profileId = "vm-1") =>
        updateSshBackend(
          { profileId },
          {
            environment: machine.environment,
            sshExchange: host.sshExchange,
            packageVersion: VERSION,
            fetchImpl: server.fetchImpl,
            publicKey: key,
            temporaryRoot: scratch("dure-backend-update-download-"),
            onProgress: (event) => progress.push(event),
          },
        ),
    };
  }

  it("does not look up or report removal pauses during an update", async () => {
    const host = linuxHost({ scheduleList: { schemaVersion: 1, complete: true, schedules: [] } });
    const report = await updater(host).run();
    expect(host.calls).not.toContain("schedule.list");
    expect(report).not.toHaveProperty("removalPausedSchedules");
  });

  it("tells its progress the package's size and how long downloading it took (#3099)", async () => {
    const host = linuxHost({
      facts: factsOutput({ running: `${INSTALL_ROOT}/versions/0.2.80+0123456789abcdef/bin/dure-control-plane` }),
    });
    const { run, progress } = updater(host);

    await run();

    expect(progress.slice(0, 3)).toEqual([
      { stage: "download", name: PAYLOAD, bytes: bytes.length, onHost: true },
      { stage: "download", name: PAYLOAD, bytes: bytes.length, hostSaid: "it has no curl" },
      { stage: "install", name: PAYLOAD, bytes: bytes.length, downloadMs: expect.any(Number) },
    ]);
    expect(Number.isSafeInteger(progress[2].downloadMs) && progress[2].downloadMs >= 0).toBe(true);
  });

  it("leaves the backend and its profile as they are when the host downloaded another package (#3290)", async () => {
    const wrong = `${STEP} lock\n${STEP} download\nsize=${bytes.length}\nsha256=${"0".repeat(64)}\n${STEP} approve\n`;
    const host = linuxHost({
      download: async ({ input, options: { onStdout } }) => {
        onStdout(Buffer.from(wrong));
        for await (const _ of input);
        return { kind: "nonzero", code: 1, stdout: Buffer.from(wrong) };
      },
    });
    const { run, profile } = updater(host);

    expect((await refusal(run())).code).toBe("release_asset_mismatch");

    expect(host.calls).toEqual(["facts"]);
    expect(profile().expected.generation).toBe(OLD_GENERATION);
  });

  it("connects with only the profile's own known_hosts file, installs, and pins the new backend", async () => {
    const host = linuxHost({
      facts: factsOutput({ running: `${INSTALL_ROOT}/versions/0.2.80+0123456789abcdef/bin/dure-control-plane` }),
    });
    const { run, profile, knownHostsPath } = updater(host);

    const report = await run();

    expect(host.calls).toEqual(["facts", "install", "descriptor", "ping", "backend.scope", "backend.release", "readiness"]);
    expect(host.streamed).toEqual([bytes]);
    // Every connection checked the host key against that file's copy alone.
    expect(host.knownHosts).toEqual([...host.downloads, ...host.calls].map(() => PINNED_KEY));
    expect(readFileSync(knownHostsPath, "utf8")).toBe(PINNED_KEY);
    expect(report).toMatchObject({
      kind: "dure.backend.update",
      hostId: null,
      destination: "dure@vm.example.test:22",
      previousRelease: "0.2.80",
      release: { version: VERSION, package: PAYLOAD },
      replaced: true,
    });
    expect(profile().expected.generation).toBe(GENERATION);
    expect(profile("other").expected.generation).not.toBe(GENERATION);
    expect(formatBackendInstallReport(report)).toContain(
      `Updated Dure ${VERSION} (${BUILD_ID}) on dure@vm.example.test:22, the backend of vm-1 (it had 0.2.80)`,
    );
    // What that did to the agents there, and what 0.2.80 ended when it was replaced (#3099).
    expect(formatBackendInstallReport(report).split("\n")).toContain(
      "Its agents keep running, and Chats keep their turn and the commands they started. " +
        "A Chat that can't be reattached keeps running for up to 15 minutes, then restarts: it loses the commands it started, though a script may run on by itself. " +
        "A backend older than 0.2.147 ends its Chats' turns and the commands they started when it is replaced.",
    );
  });

  it("reads a profile written by hand without the optional fields", async () => {
    const host = linuxHost();
    const { run, profile } = updater(host, {
      profile: {
        deadlineMs: undefined,
        transport: { kind: "ssh", host: "vm.example.test", port: 22, user: "dure", endpoint: { kind: "tcp", host: "127.0.0.1", port: 6767 } },
      },
    });

    await run();

    expect(profile().expected.generation).toBe(GENERATION);
  });

  it("refuses a release older than the one running there, before downloading", async () => {
    const host = linuxHost({
      facts: factsOutput({ running: `${INSTALL_ROOT}/versions/0.2.90+0123456789abcdef/bin/dure-control-plane` }),
    });
    const { run, profile } = updater(host);

    const error = await refusal(run());

    expect(error.code).toBe("backend_install_downgrade_refused");
    expect(error.message).toBe(
      "that host has a newer Dure release, or data from one: that host last ran Dure 0.2.90, newer than this computer's 0.2.88",
    );
    expect(host.calls).toEqual(["facts"]);
    expect(profile().expected.generation).toBe(OLD_GENERATION);
  });

  it("changes nothing on a host that ends the user's processes at logout and won't let the user linger", async () => {
    const host = linuxHost({
      facts: factsOutput({ login: ENDS_AT_LOGOUT }),
      lingering: () => success("Linger=no\n"),
    });
    const { run, profile } = updater(host);

    const error = await refusal(run());

    expect(error.code).toBe("backend_install_lingering_refused");
    expect(error.message).toMatch(/then try again\. Nothing was installed$/);
    expect(host.calls).toEqual(["facts", "lingering"]);
    expect(profile().expected.generation).toBe(OLD_GENERATION);
  });

  it("says which older backend kept the update from finishing, and the command that shows it there", async () => {
    const failed = (code, options) => linuxHost({
      install: () => ({
        kind: "nonzero",
        code: 1,
        stdout: Buffer.from(
          `${STEP} install\n${json({ buildId: BUILD_ID, installRoot: INSTALL_ROOT })}\n${STEP} activate\n${json({ error: { code } })}\n`,
        ),
      }),
      ...options,
    });
    const message = async (host) => {
      const error = await refusal(updater(host).run());
      expect(error.code).toBe("backend_install_host_failed");
      return error.message;
    };
    const previous = (state) => () => success(json({ state }));
    const command = `'${INSTALL_ROOT}/versions/${BUILD_ID}/bin/dure' backend previous`;
    const hung = "An older Dure backend on vm.example.test is still running and doesn't answer, so the update didn't finish. " +
      `To see it and end it, run this on vm.example.test:\n  ${command}`;

    const host = failed("recovering", { previous: previous("hung") });
    expect(await message(host)).toBe(hung);
    // The server has its commands back before anything else is asked.
    expect(host.calls.slice(0, 4)).toEqual(["facts", "install", "rollback", "previous"]);
    expect(await message(failed("recovering", { previous: previous("unverified") }))).toBe(
      "An older Dure backend on vm.example.test is still running, so the update didn't finish. " +
        `To see it, run this on vm.example.test:\n  ${command}`,
    );
    expect(await message(failed("recovering", { previous: previous("hung"), rollback: () => success("superseded\n") }))).toBe(
      `${hung}\nAnother install there has replaced them since, so they were left as it put them.`,
    );

    // One that answers, or none, explains nothing, and neither does a failure
    // of another kind beside one that hangs.
    for (const state of ["answers", "none"]) {
      expect(await message(failed("recovering", { previous: previous(state) })))
        .toContain('activate step: {"error":{"code":"recovering"}} The host\'s previous Dure commands were restored.');
    }
    const other = failed("local_backend_login_environment_unavailable", { previous: previous("hung") });
    expect(await message(other)).toContain("local_backend_login_environment_unavailable");
    expect(other.calls).not.toContain("previous");
  });

  it("refuses while another computer installs there, and changes nothing", async () => {
    const host = linuxHost({
      install: () => ({ kind: "nonzero", code: 75, stdout: Buffer.from(`${STEP} lock\n`) }),
    });
    const { run } = updater(host);

    const error = await refusal(run());

    expect(error.code).toBe("backend_install_host_busy");
    expect(host.calls).not.toContain("rollback");
  });

  it("reports a lock step that failed for another reason as a failure, not a busy host", async () => {
    const host = linuxHost({
      install: () => ({
        kind: "nonzero",
        code: 1,
        stdout: Buffer.from(`${STEP} lock\nflock: 9: Bad file descriptor\n`),
      }),
    });
    const { run } = updater(host);

    const error = await refusal(run());

    expect(error.code).toBe("backend_install_host_failed");
    expect(error.message).toContain("lock step: flock: 9: Bad file descriptor");
    expect(host.calls).not.toContain("rollback");
  });

  it("pins the backend that runs after a failed activation, not the one that stopped", async () => {
    const other = `${INSTALL_ROOT}/versions/0.2.90+0123456789abcdef/bin/dure-control-plane`;
    const host = linuxHost({ install: () => success(installOutput({ running: other })) });
    const { run, profile } = updater(host);

    const error = await refusal(run());

    expect(error.code).toBe("backend_install_backend_mismatch");
    expect(host.calls).toEqual(["facts", "install", "rollback", "descriptor", "ping", "backend.scope", "backend.release"]);
    expect(profile().expected.generation).toBe(GENERATION);
  });

  it("keeps the profile as it was when nothing answers after a failure", async () => {
    const host = linuxHost({ install: () => ({ kind: "timeout", stdout: Buffer.from(`${STEP} activate\n`) }) });
    const unreachable = { ...host, sshExchange: async (argv, input) => {
      const exchange = await host.sshExchange(argv, input);
      return host.calls.at(-1) === "descriptor" ? { kind: "timeout", stdout: Buffer.alloc(0) } : exchange;
    } };
    const { run, profile } = updater(unreachable);

    const error = await refusal(run());

    expect(error.code).toBe("backend_install_ssh_failed");
    expect(profile().expected.generation).toBe(OLD_GENERATION);
  });

  it("updates only a profile that reaches its backend over SSH", async () => {
    const host = linuxHost();
    const { run } = updater(host);

    expect((await refusal(run("missing"))).code).toBe("backend_profiles_selection_not_found");
    expect(host.calls).toEqual([]);
  });
});

describe("dure backend repin", () => {
  const repin = (host, machine, profileId = "vm-1", options = {}) =>
    repinSshBackendProfile(
      { profileId, ...options },
      { environment: machine.environment, sshExchange: host.sshExchange },
    );
  const OTHER_INSTANCE = `backend-scope-${"b2".repeat(24)}`;

  it("records on the profile's Host link which instance and release it pinned, and clears an earlier update", async () => {
    const machine = computer({
      link: { lastAutomaticRepin: { fromRelease: "0.2.80", toRelease: "0.2.81", atMs: 1 }, laterField: true },
    });

    await repin(linuxHost(), machine);

    expect(machine.link()).toEqual({
      profileId: "vm-1", hostId: "vm-host", laterField: true, generation: GENERATION, instanceId: INSTANCE, release: VERSION,
    });
  });

  it.each([
    ["a newer release", "0.2.87", `updated from Dure 0.2.87 to ${VERSION}`],
    ["the same release", VERSION, `the same install on Dure ${VERSION}`],
  ])("pins the same instance on %s by itself with --if-updated, and records that update", async (_, pinned, said) => {
    const machine = computer({ link: { generation: OLD_GENERATION, instanceId: INSTANCE, release: pinned } });

    expect(machine.profile().transport.endpoint.path).toBe(socketPath(OLD_GENERATION));

    const report = await repin(linuxHost(), machine, "vm-1", { ifUpdated: true });

    expect(report.update).toEqual({ fromRelease: pinned, toRelease: VERSION, atMs: expect.any(Number) });
    expect(machine.profile().expected.generation).toBe(GENERATION);
    // The update serves at a socket of another name, which the profile follows.
    expect(machine.profile().transport.endpoint).toEqual({ kind: "unix_socket", path: socketPath(GENERATION) });
    expect(machine.link()).toEqual({
      profileId: "vm-1", hostId: "vm-host", generation: GENERATION, instanceId: INSTANCE, release: VERSION,
      lastAutomaticRepin: report.update,
    });
    expect(formatBackendProfileRepinReport(report).split("\n")[0]).toBe(
      `Pinned backend profile vm-1 to the backend now running on dure@vm.example.test:22, ${said}`,
    );
  });

  it.each([
    ["another install", { instanceId: OTHER_INSTANCE, release: "0.2.87" }, {}, "backend_profiles_repin_other_install"],
    ["an older release", { instanceId: INSTANCE, release: "0.2.89" }, {}, "backend_profiles_repin_older_release"],
    ["a pin with no record", { generation: undefined }, {}, "backend_profiles_repin_unrecorded"],
    // A pin since, by an older Dure or one whose record failed, left it stale.
    ["a record of an earlier pin", { generation: "local-v1-eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee", instanceId: INSTANCE, release: "0.2.87" }, {}, "backend_profiles_repin_unrecorded"],
    ["an instance that can't be read", { instanceId: INSTANCE, release: "0.2.87" }, { instanceId: "not-a-scope" }, "backend_profiles_repin_unchecked"],
  ])("refuses %s with --if-updated, and writes nothing", async (_, link, backend, code) => {
    const machine = computer({ link: { generation: OLD_GENERATION, ...link } });
    const before = machine.link();

    const error = await refusal(repin(linuxHost(backend), machine, "vm-1", { ifUpdated: true }));

    expect(error.code).toBe(code);
    expect(error.message).toContain("Nothing was written.");
    expect(machine.profile().expected.generation).toBe(OLD_GENERATION);
    expect(machine.link()).toEqual(before);
  });

  it("names both releases when the backend there is older than the one pinned", async () => {
    const machine = computer({ link: { generation: OLD_GENERATION, instanceId: INSTANCE, release: "0.2.89" } });

    const error = await refusal(repin(linuxHost(), machine, "vm-1", { ifUpdated: true }));

    expect(error.message).toContain(`: it runs Dure ${VERSION}, and this profile pinned 0.2.89.`);
    // For the app to name them too.
    expect(backendProfileAddErrorReport(error).error).toEqual({
      code: "backend_profiles_repin_older_release",
      message: error.message,
      releases: { running: VERSION, pinned: "0.2.89" },
    });
  });

  it("puts back no profile that was removed while it was pinned again", async () => {
    const machine = computer({ link: { generation: OLD_GENERATION, instanceId: INSTANCE, release: "0.2.87" } });
    const host = linuxHost();
    const catalogPath = join(machine.environment.DURE_HOME, "backend-profiles.json");
    const removeWhileItReads = async (argv, input, options) => {
      const answer = await host.sshExchange(argv, input, options);
      if (host.calls.at(-1) === "backend.release") {
        const catalog = JSON.parse(readFileSync(catalogPath, "utf8"));
        catalog.profiles = catalog.profiles.filter(({ id }) => id !== "vm-1");
        writeFileSync(catalogPath, `${json(catalog)}\n`, { mode: 0o600 });
      }
      return answer;
    };

    const error = await refusal(
      repin({ ...host, sshExchange: removeWhileItReads }, machine, "vm-1", { ifUpdated: true }),
    );

    expect(error.code).toBe("backend_profiles_selection_not_found");
    expect(machine.profile()).toBeUndefined();
    expect(machine.profile("other")).toBeDefined();
  });

  it("follows no update for a profile that already pins the backend there, and keeps the one it followed", async () => {
    const followed = { fromRelease: "0.2.87", toRelease: VERSION, atMs: 1 };
    const machine = computer({
      profile: { expected: { ...computer().profile().expected, generation: GENERATION } },
      link: { generation: GENERATION, instanceId: INSTANCE, release: VERSION, lastAutomaticRepin: followed },
    });

    const report = await repin(linuxHost(), machine, "vm-1", { ifUpdated: true });

    expect(report.update).toBeUndefined();
    expect(machine.link().lastAutomaticRepin).toEqual(followed);
  });

  it("gives the instance and release reads the probe's own deadline", async () => {
    const host = linuxHost();

    // A profile's own deadline is long: `profiles add` writes 185 s.
    const machine = computer({
      profile: { deadlineMs: 185_000 },
      link: { generation: OLD_GENERATION, instanceId: INSTANCE, release: "0.2.87" },
    });

    await repin(host, machine, "vm-1", { ifUpdated: true });

    // Bounded as the ping is, not by the profile's longer request deadline.
    expect(host.deadlines["backend.scope"]).toBe(host.deadlines["backend.ping"]);
    expect(host.deadlines["backend.release"]).toBe(host.deadlines["backend.ping"]);
  });

  it("refuses with --if-updated a profile that pins no host key, before it connects anywhere (#2232)", async () => {
    const host = linuxHost();
    const machine = computer({
      link: { generation: OLD_GENERATION, instanceId: INSTANCE, release: "0.2.87" },
    });
    // The person stopped trusting the one key the profile pinned.
    writeFileSync(machine.knownHostsPath, "# no key\n", { mode: 0o600 });

    const error = await refusal(repin(host, machine, "vm-1", { ifUpdated: true }));

    expect(error.code).toBe("backend_transport_host_key_not_pinned");
    expect(host.calls).toEqual([]);
    expect(machine.profile().expected.generation).toBe(OLD_GENERATION);
  });

  it("refuses with --if-updated a profile that is no Host's backend", async () => {
    const machine = computer();

    const error = await refusal(repin(linuxHost(), machine, "vm-1", { ifUpdated: true }));

    expect(error.code).toBe("backend_profiles_repin_unrecorded");
    expect(machine.profile().expected.generation).toBe(OLD_GENERATION);
  });

  it("pins the backend now running there with only the profile's own known_hosts file, and installs nothing", async () => {
    const host = linuxHost();
    const machine = computer();

    const report = await repin(host, machine);

    expect(host.calls).toEqual(["descriptor", "ping", "backend.scope", "backend.release"]);
    // Every connection, the instance and release reads too, trusts only the profile's own key.
    expect(host.knownHosts).toEqual(host.calls.map(() => PINNED_KEY));
    expect(readFileSync(machine.knownHostsPath, "utf8")).toBe(PINNED_KEY);
    expect(report).toMatchObject({
      kind: "dure.backend_profiles.repin",
      destination: "dure@vm.example.test:22",
      previousGeneration: OLD_GENERATION,
      profile: { id: "vm-1", expected: { backendId: "dure-local", generation: GENERATION } },
    });
    expect(machine.profile().expected).toMatchObject({ generation: GENERATION, capabilities: CAPABILITIES });
    expect(machine.profile().transport.endpoint).toEqual({ kind: "unix_socket", path: socketPath(GENERATION) });
    expect(machine.profile("other").expected.generation).not.toBe(GENERATION);
    expect(formatBackendProfileRepinReport(report)).toBe(
      [
        "Pinned backend profile vm-1 to the backend now running on dure@vm.example.test:22",
        "  backend: dure-local@01234567",
        `  capabilities: ${CAPABILITIES.length}`,
        "Use it with --backend vm-1, for example: dure runs list --backend vm-1",
      ].join("\n"),
    );
  });

  it("says when the profile already pins the backend running there", async () => {
    const host = linuxHost();
    const machine = computer();
    await repin(host, machine);

    const report = await repin(host, machine);

    expect(formatBackendProfileRepinReport(report).split("\n")[0]).toBe(
      "Backend profile vm-1 already pins the backend running on dure@vm.example.test:22",
    );
  });

  it("refuses a host that now runs another backend, and writes nothing", async () => {
    const host = linuxHost({ backendId: "other-backend" });
    const machine = computer();

    const error = await refusal(repin(host, machine));

    expect(error.code).toBe("backend_profiles_repin_other_backend");
    expect(error.message).toBe(
      "that host now runs another backend than the one this profile pins: it runs other-backend, " +
        "not dure-local, and nothing was written. If you trust it, add this profile again with " +
        "`dure profiles add` with the same ID and --host",
    );
    expect(machine.profile().expected.generation).toBe(OLD_GENERATION);
  });

  it("keeps the profile as it was when its host can't be reached", async () => {
    const host = { sshExchange: async () => ({ kind: "timeout", stdout: Buffer.alloc(0) }) };
    const machine = computer();

    const error = await refusal(repin(host, machine));

    expect(error.code).toBe("backend_profiles_add_ssh_failed");
    expect(machine.profile().expected.generation).toBe(OLD_GENERATION);
  });

  it("repins only a profile that reaches its backend over SSH", async () => {
    const host = linuxHost();
    const machine = computer({
      profile: {
        transport: { kind: "local", endpoint: { kind: "unix_socket", path: socketPath(GENERATION) } },
        auth: { kind: "peer" },
        trust: { kind: "local_peer" },
      },
    });

    expect((await refusal(repin(host, machine))).code).toBe("backend_profiles_update_not_ssh");
    expect((await refusal(repin(host, machine, "missing"))).code).toBe(
      "backend_profiles_selection_not_found",
    );
    expect(host.calls).toEqual([]);
  });
});
