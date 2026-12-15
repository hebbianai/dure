import { randomBytes } from "node:crypto";
import { closeSync, createReadStream, fstatSync, mkdtempSync, openSync, readSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Readable } from "node:stream";
import { providerSignInNext } from "./app-ssh-hosts.mjs";
import { BOOT_SERVICE_ID } from "./backend-boot-service.mjs";
import {
  HOST_FACTS_SCRIPT,
  assessHost,
  hostInstallCommand,
  hostReadiness,
  hostReadinessScript,
  hostRollbackScript,
  hostSteps,
  installSpace,
  installedBuild,
  parseHostFacts,
  stepOutput,
  stepRefusal,
  stepRollsBack,
} from "./backend-install-host.mjs";
import {
  backendProfileAddErrorReport,
  withPinnedProfileHost,
  withRegisteredSshHost,
} from "./backend-profile-add.mjs";
import { describeSshFailure } from "./backend-ssh-dial.mjs";
import { SSH_STDIN_SHELL } from "./backend-transport.mjs";
import { linuxBackendPayload } from "./release-assets.mjs";
import {
  ReleaseDownloadError,
  downloadVerifiedReleaseAsset,
  readReleaseAssetRange,
} from "./release-download.mjs";

// `dure backend install`: set up the Dure backend of this CLI's release on a
// registered Linux SSH host, then pin its profile like `dure profiles add`.
// `dure backend update`: the same on the host an existing profile reaches,
// over that profile's own known_hosts file and credential (#1751).
//
// 1. Read the host without changing it, and refuse a host this release
//    cannot run on, or a downgrade, before downloading anything.
// 2. Download the release's backend payload for the host's architecture (the
//    Dure CLI tree alone, about half the Debian package) and verify it here,
//    before any byte leaves this machine; refuse a host without room for it.
// 3. Install it the way a source install does (`dure install --global`, then
//    `dure backend activate`), keeping the global commands it replaces. If
//    that fails, or the backend now running is not this build, put them back.
// 4. Pin the profile; only then set the host up to start the backend when it
//    boots, prefetch the Claude chat runtime and ask the host's `dure doctor`
//    what is not ready yet, which cannot fail the install.
//
// One computer at a time: the host holds a lock while it installs. A release
// older than the one installed or running there is refused.
//
// `dure backend install --check` makes the same refusals without changing the
// host or downloading the payload: it reads the host and the payload's last
// four bytes, and says how much room the install needs there and how much is
// free.

const API_VERSION = "dure.backend-install/v1";
const FACTS_DEADLINE_MS = 60_000;
const INSTALL_DEADLINE_MS = 30 * 60_000;
const ROLLBACK_DEADLINE_MS = 60_000;
const READINESS_DEADLINE_MS = 20 * 60_000;
const MAX_FACTS_BYTES = 16 * 1024;
const MAX_OUTPUT_BYTES = 1024 * 1024;
// The smallest gzip file: a 10-byte header and an 8-byte trailer.
const GZIP_MIN_BYTES = 18;
const SOURCE_BUILD_GUIDE = "https://docs.dureai.dev/en/cli-and-automation#add-a-remote-backend";
const SOURCE_BUILD_FALLBACK =
  `To set this host up anyway, build the Dure CLI from source there and run dure backend activate: ${SOURCE_BUILD_GUIDE}`;

const MESSAGES = Object.freeze({
  backend_install_host_is_mac: "dure backend install sets up Linux hosts",
  backend_install_host_unsupported:
    "dure backend install sets up Linux x86_64 and ARM64 hosts with a 64-bit userland",
  backend_install_libc_unsupported: "this release's Linux backend needs glibc",
  backend_install_downgrade_refused: "that host runs a newer Dure release",
  backend_install_disk_insufficient: "that host does not have room for this release",
  backend_install_ssh_failed:
    "the connection to that SSH host failed while installing; run the command again",
  backend_install_package_unreadable:
    "the release's backend payload has an unexpected layout; nothing was installed",
  backend_install_host_failed: "installing the Dure backend on that SSH host failed",
  backend_install_backend_mismatch:
    "the backend running on that host after activation is not the build just installed",
  backend_install_host_busy:
    "another computer is installing or updating Dure on that host; try again when it is done",
});

/** Refusals of a host that a source build there can still serve. */
const SOURCE_BUILD_REFUSALS = new Set([
  "backend_install_host_unsupported",
  "backend_install_libc_unsupported",
  "backend_install_disk_insufficient",
  "backend_install_package_unreadable",
]);

class BackendInstallError extends Error {
  constructor(code, { detail, cause } = {}) {
    const stated = detail === undefined ? MESSAGES[code] : `${MESSAGES[code]}: ${detail}`;
    super(
      SOURCE_BUILD_REFUSALS.has(code) ? `${stated}. ${SOURCE_BUILD_FALLBACK}` : stated,
      { cause },
    );
    this.code = code;
    this.name = "BackendInstallError";
  }
}

function fail(code, options) {
  throw new BackendInstallError(code, options);
}

function runScript(run, script, deadlineMs, maxResponseBytes = MAX_OUTPUT_BYTES) {
  return run(SSH_STDIN_SHELL, Buffer.from(script, "utf8"), { deadlineMs, maxResponseBytes });
}

async function readHostFacts(run) {
  const exchange = await runScript(run, HOST_FACTS_SCRIPT, FACTS_DEADLINE_MS, MAX_FACTS_BYTES);
  if (exchange?.kind !== "success") {
    fail("backend_install_ssh_failed", { detail: describeSshFailure(exchange) });
  }
  return parseHostFacts(exchange.stdout);
}

/** What a gzip payload of `size` bytes whose last four bytes are `trailer`
 * unpacks to, in KiB: the size its one member records last (RFC 1952 ISIZE,
 * modulo 4 GiB, far above any payload). The install and `--check` both size
 * the payload here. */
function unpackedSizeKiB(size, trailer) {
  if (size < GZIP_MIN_BYTES || trailer.length !== 4) {
    fail("backend_install_package_unreadable", { detail: "not a gzip archive" });
  }
  return Math.ceil(trailer.readUInt32LE(0) / 1024);
}

/** The downloaded payload `file`'s unpacked size in KiB. */
function payloadSizeKiB(file) {
  const fd = openSync(file, "r");
  try {
    const { size } = fstatSync(fd);
    const magic = Buffer.alloc(2);
    const trailer = Buffer.alloc(4);
    if (
      size < GZIP_MIN_BYTES ||
      readSync(fd, magic, 0, 2, 0) !== 2 ||
      magic[0] !== 0x1f ||
      magic[1] !== 0x8b
    ) {
      fail("backend_install_package_unreadable", { detail: "not a gzip archive" });
    }
    return unpackedSizeKiB(size, trailer.subarray(0, readSync(fd, trailer, 0, 4, size - 4)));
  } finally {
    closeSync(fd);
  }
}

/** Release payload `name`'s unpacked size in KiB, as `payloadSizeKiB` reads it
 * from the downloaded payload, read here from the payload's last four bytes
 * alone. */
async function releasePayloadSizeKiB({ packageVersion, fetchImpl }, name) {
  let size;
  const trailer = await readReleaseAssetRange({
    version: packageVersion,
    name,
    range: (recorded) => {
      size = recorded;
      return [recorded - 4, recorded - 1];
    },
    ...(fetchImpl === undefined ? {} : { fetchImpl }),
  });
  return unpackedSizeKiB(size, trailer);
}

/** Put back the global commands install `token` replaced; says what
 * happened. A connection refused before it dialled, as when the app stopped
 * trusting the host's key meanwhile, restores nothing and says why. */
async function rollBack(run, token) {
  let exchange;
  try {
    exchange = await runScript(run, hostRollbackScript(token), ROLLBACK_DEADLINE_MS);
  } catch (error) {
    return `Restoring the host's previous Dure commands was not tried (${error?.code ?? "unavailable"}); run dure backend activate there.`;
  }
  const said = exchange?.kind === "success" ? exchange.stdout.toString("utf8") : "";
  if (said.includes("restored")) return "The host's previous Dure commands were restored.";
  if (said.includes("superseded")) {
    return "Another install there has replaced them since, so they were left as it put them.";
  }
  return "Restoring the host's previous Dure commands failed; run dure backend activate there.";
}

/** Stream the payload to the host and install it as run `token`, or put
 * back what was there and fail. The payload is opened only once the
 * connection reads it, so one refused before it dials opens nothing. */
async function installOnHost(run, file, token, { allowDowngrade }) {
  const archive = Readable.from(
    (async function* () {
      yield* createReadStream(file);
    })(),
    { objectMode: false },
  );
  let exchange;
  try {
    exchange = await run(hostInstallCommand(token, { allowDowngrade }), archive, {
      deadlineMs: INSTALL_DEADLINE_MS,
      maxResponseBytes: MAX_OUTPUT_BYTES,
    });
  } finally {
    archive.destroy();
  }
  const { steps, last } = hostSteps(exchange?.stdout ?? Buffer.alloc(0));
  if (exchange?.kind !== "success") {
    if (exchange?.kind !== "nonzero" || last === undefined) {
      fail("backend_install_ssh_failed", { detail: describeSshFailure(exchange) });
    }
    const refused = stepRefusal(last, exchange.code);
    if (refused) fail(refused);
    const output = stepOutput(steps, last);
    const failure = output ? `${last} step: ${output}` : `${last} step exited with ${exchange.code}`;
    const restored = stepRollsBack(last) ? ` ${await rollBack(run, token)}` : "";
    fail("backend_install_host_failed", { detail: `${failure}${restored}` });
  }
  const build = installedBuild(steps);
  if (build === null) {
    fail("backend_install_host_failed", {
      detail: `the host did not report the installed build. ${await rollBack(run, token)}`,
    });
  }
  if (!build.current) {
    fail("backend_install_backend_mismatch", {
      detail: `${build.runningExecutable ?? "no backend"} runs instead of ${build.buildId}. ${await rollBack(run, token)}`,
    });
  }
  return build;
}

/** What the host still misses. A connection that ends here, or is refused
 * before it dials, leaves the install in place, so it is reported as an
 * unfinished check. */
async function readHostReadiness(run, token) {
  let exchange;
  try {
    exchange = await runScript(run, hostReadinessScript(token), READINESS_DEADLINE_MS);
  } catch (error) {
    return { checked: false, missing: [], incomplete: error?.code ?? "unavailable" };
  }
  const missing =
    exchange?.kind === "success" ? hostReadiness(hostSteps(exchange.stdout).steps) : null;
  return missing === null
    ? { checked: false, missing: [], incomplete: exchange?.kind ?? "unavailable" }
    : { checked: true, missing };
}

/**
 * Read an opened host, download and verify this CLI's release for it, then
 * let `stream` put it on the host (`stream(install)` runs `install()`, which
 * streams the package and activates it). Refusals all come before the
 * download, or before a byte reaches the host.
 */
async function installRelease(
  host,
  { packageVersion, allowDowngrade, downgradeFlag, fetchImpl, publicKey, temporaryRoot, onProgress },
  stream = (install) => install(),
) {
  const assessed = assessHost(await readHostFacts(host.run), {
    packageVersion,
    allowDowngrade,
    downgradeFlag,
  });
  if (assessed.refusal) fail(assessed.refusal.code, { detail: assessed.refusal.detail });
  const name = linuxBackendPayload(assessed.arch, packageVersion);
  const directory = mkdtempSync(join(temporaryRoot, "dure-backend-install-"));
  try {
    onProgress({ stage: "download", name });
    const asset = await downloadVerifiedReleaseAsset({
      version: packageVersion,
      name,
      directory,
      ...(fetchImpl === undefined ? {} : { fetchImpl }),
      ...(publicKey === undefined ? {} : { publicKey }),
    });
    const { refusal: noRoom } = installSpace(assessed.freeKiB, payloadSizeKiB(asset.file));
    if (noRoom) fail(noRoom.code, { detail: noRoom.detail });
    onProgress({ stage: "install", name: asset.name });
    // Names this run on the host, so its rollback and checks act on its own
    // backup only.
    const token = randomBytes(16).toString("hex");
    const build = await stream(() => installOnHost(host.run, asset.file, token, { allowDowngrade }));
    return { assessed, asset, build, token };
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
}

/** Pin the backend now running, then ask what the host still misses. */
async function reportInstall(kind, host, { assessed, asset, build, token }, { packageVersion, onProgress }) {
  onProgress({ stage: "connect" });
  const added = await host.pin();
  onProgress({ stage: "check" });
  return {
    schemaVersion: 1,
    apiVersion: API_VERSION,
    kind,
    hostId: added.hostId,
    release: { version: packageVersion, package: asset.name, sha256: asset.sha256 },
    previousRelease: assessed.runningVersion ?? assessed.installedVersion,
    cli: { buildId: build.buildId },
    readiness: await readHostReadiness(host.run, token),
    replaced: added.replaced,
    profile: added.profile,
  };
}

/** The options that choose and fetch the release, apart from those that open
 * the host. */
function releaseOptions({
  packageVersion,
  allowDowngrade = false,
  downgradeFlag,
  fetchImpl,
  publicKey,
  temporaryRoot = tmpdir(),
  onProgress = () => {},
  ...hostDependencies
}) {
  return [
    { packageVersion, allowDowngrade, downgradeFlag, fetchImpl, publicKey, temporaryRoot, onProgress },
    hostDependencies,
  ];
}

/**
 * Install this CLI's release on one registered app SSH host and pin its
 * profile. `onProgress` hears each stage, since the package is large.
 */
export function installSshBackend(request, given) {
  const [options, hostDependencies] = releaseOptions(given);
  return withRegisteredSshHost(request, hostDependencies, async (host) =>
    reportInstall("dure.backend.install", host, await installRelease(host, options), options),
  );
}

/**
 * Whether `installSshBackend` would install this CLI's release on the host:
 * the same refusals before the download, and the room it needs there,
 * without changing the host or downloading the package. Resolves a report
 * with `refusal` null when it would, and the refusal otherwise.
 */
export function checkSshBackendInstall(request, given) {
  const [options, hostDependencies] = releaseOptions(given);
  return withRegisteredSshHost(request, hostDependencies, async (host) => {
    const assessed = assessHost(await readHostFacts(host.run), options);
    const report = {
      schemaVersion: 1,
      apiVersion: API_VERSION,
      kind: "dure.backend.install.check",
      hostId: request.hostId,
      release: { version: options.packageVersion },
      space: null,
      refusal: null,
    };
    const refused = (refusal) => {
      const error = new BackendInstallError(refusal.code, { detail: refusal.detail });
      return { code: error.code, message: error.message };
    };
    if (assessed.refusal) return { ...report, refusal: refused(assessed.refusal) };
    const name = linuxBackendPayload(assessed.arch, options.packageVersion);
    const space = installSpace(assessed.freeKiB, await releasePayloadSizeKiB(options, name));
    return {
      ...report,
      release: { version: options.packageVersion, package: name },
      space: {
        neededBytes: space.neededKiB * 1024,
        freeBytes: assessed.freeKiB === null ? null : assessed.freeKiB * 1024,
      },
      refusal: space.refusal ? refused(space.refusal) : null,
    };
  });
}

export function formatBackendInstallCheckReport({ hostId, release, space, refusal }) {
  const megabytes = (bytes) => `${Math.ceil(bytes / (1024 * 1024))} MB`;
  const room =
    space === null
      ? []
      : [
          `  needs ${megabytes(space.neededBytes)} there; ${
            space.freeBytes === null ? "its free space is unknown" : `${megabytes(space.freeBytes)} free`
          }`,
        ];
  return [
    refusal === null
      ? `Dure ${release.version} can be installed on SSH host ${hostId}`
      : `Dure ${release.version} can't be installed on SSH host ${hostId}: ${refusal.message}`,
    ...room,
  ].join("\n");
}

/**
 * Update the backend profile `profileId` reaches to this CLI's release, over
 * that profile's own known_hosts file and credential, and pin it again. It
 * never installs an older release than the one installed or running there. If
 * installing fails once the host may have changed, the profile is pinned to
 * whatever backend runs there then; when none answers it is left as it was.
 */
export function updateSshBackend(request, given) {
  const [options, hostDependencies] = releaseOptions({
    ...given,
    allowDowngrade: false,
    downgradeFlag: null,
  });
  return withPinnedProfileHost(request, hostDependencies, async (host) => {
    const installed = await installRelease(host, options, async (install) => {
      try {
        return await install();
      } catch (error) {
        await host.pin().catch(() => {});
        throw error;
      }
    });
    return {
      ...(await reportInstall("dure.backend.update", host, installed, options)),
      destination: host.destination,
    };
  });
}

export function backendInstallErrorReport(error) {
  const typed =
    error instanceof BackendInstallError || error instanceof ReleaseDownloadError
      ? { code: error.code, message: error.message }
      : backendProfileAddErrorReport(error).error;
  return {
    schemaVersion: 1,
    apiVersion: API_VERSION,
    kind: "dure.backend.install.error",
    error: typed,
  };
}

function readinessLines({ checked, missing, incomplete }, hostId, command) {
  if (!checked) {
    return [
      `The backend is installed, but checking what ${hostId} still misses did not finish (${incomplete}).`,
      `  Run dure backend ${command} again to finish.`,
    ];
  }
  const boots = missing.some((item) => item.id === BOOT_SERVICE_ID)
    ? []
    : [`${hostId} starts its backend again when it restarts.`];
  if (missing.length === 0) return [...boots, `${hostId} is ready.`];
  return [
    ...boots,
    `Not ready yet on ${hostId} (run the commands there):`,
    ...missing.map((item) => `  ✗ ${item.label} — ${item.guidance ?? item.fixCommand ?? item.state}`),
  ];
}

export function formatBackendInstallReport(report) {
  const { id, expected } = report.profile;
  const previous =
    report.previousRelease === null || report.previousRelease === report.release.version
      ? ""
      : ` (it had ${report.previousRelease})`;
  const update = report.kind === "dure.backend.update";
  const where = update ? `${report.destination}, the backend of ${id}` : `SSH host ${report.hostId}`;
  const host = update ? id : report.hostId;
  return [
    `${update ? "Updated" : "Installed"} Dure ${report.release.version} (${report.cli.buildId}) on ${where}${previous}`,
    `  package: ${report.release.package} sha256:${report.release.sha256}`,
    `${report.replaced ? "Refreshed" : "Added"} backend profile ${id}`,
    `  backend: ${expected.backendId}@${expected.generation}`,
    ...readinessLines(report.readiness, host, update ? "update" : "install"),
    `Use it with --backend ${id}, for example: dure runs list --backend ${id}`,
    providerSignInNext(id),
  ].join("\n");
}
