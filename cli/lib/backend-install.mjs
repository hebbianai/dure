import { randomBytes } from "node:crypto";
import { closeSync, createReadStream, fstatSync, mkdtempSync, openSync, readSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { PassThrough, Readable } from "node:stream";
import { createGunzip } from "node:zlib";
import { providerSignInNext } from "./app-ssh-hosts.mjs";
import { BOOT_SERVICE_ID } from "./backend-boot-service.mjs";
import { formatAppSshHostLabel } from "./ssh-host-selection.mjs";
import {
  HOST_DOWNLOAD_SECONDS,
  HOST_FACTS_SCRIPT,
  HOST_LINGERING_SCRIPT,
  assessHost,
  hostCannotDownload,
  hostDownloadCommand,
  hostDownloadReport,
  hostInstallCommand,
  hostLingering,
  hostReadiness,
  hostReadinessScript,
  hostReleaseCleanup,
  hostRollbackScript,
  hostSteps,
  installSpace,
  installedBuild,
  olderBackendCommand,
  olderBackendState,
  parseHostFacts,
  stepOutput,
  stepRefusal,
  stepRollsBack,
} from "./backend-install-host.mjs";
import {
  backendProfileAddErrorReport,
  hostLinkLines,
  withPinnedProfileHost,
  withRegisteredSshHost,
} from "./backend-profile-add.mjs";
import { BACKEND_REPLACEMENT_EFFECT, backendReplacementLimits } from "./backend-release-record.mjs";
import { describeSshFailure, isExplained, sshRefusal } from "./backend-ssh-dial.mjs";
import { removalPausedSchedules } from "./backend-stops.mjs";
import { SSH_STDIN_SHELL } from "./backend-transport.mjs";
import { releaseCleanupLines } from "./backend-releases-command.mjs";
import { debDataArchive, debInstalledSizeFromHead, debInstalledSizeKiB } from "./deb-archive.mjs";
import { LINGERING_FIX_COMMAND } from "./host-lingering.mjs";
import {
  BACKEND_PAYLOAD_ROOT,
  LINUX_DEB_DURE_CLI_PAYLOAD,
  linuxBackendPayload,
  linuxDebPackage,
} from "./release-assets.mjs";
import {
  ReleaseDownloadError,
  downloadVerifiedReleaseAsset,
  readReleaseAsset,
  readReleaseAssetRange,
  releaseAssetVerifier,
} from "./release-download.mjs";
import { shortId } from "./short-id.mjs";

// `dure backend install`: set up the Dure backend of this CLI's release on a
// registered Linux SSH host, then pin its profile like `dure profiles add`.
// `dure backend update`: the same on the host an existing profile reaches,
// over that profile's own known_hosts file and credential (#1751).
//
// 1. Read the host without changing it, and refuse a host this release
//    cannot run on, or a downgrade, before downloading anything.
// 2. Have the host download the release's backend payload for its architecture
//    (the Dure CLI tree alone, about half the Debian package) into a folder of
//    its own, and report the file's size and digests (#3290). They are checked
//    here, against the release's record and signature that this computer read
//    and the key this CLI pins; only then is the host told to unpack that
//    file. A file that doesn't match stops the install. A host that can't
//    download it gets it from here instead: downloaded and verified on this
//    computer before any byte leaves it. Either way, refuse a host without
//    room for it.
//    A release from before the payloads has only its Debian package, whose
//    data member carries the same tree: that release installs from it, sent
//    from here, with the room rule it always had.
// 3. On a host that ends a user's processes at logout, ask it to let the user
//    linger, which the backend needs to outlive the install's login. Refuse
//    when it won't (#1429).
// 4. Install it the way a source install does (`dure install --global`, then
//    `dure backend activate`), keeping the global commands it replaces. If
//    that fails, or the backend now running is not this build, put them back.
// 5. Pin the profile; only then have the host move its approved integrations to
//    this release and remove the releases nothing uses any more, set it up to
//    start the backend when it boots, fetch the new Claude chat runtime if an
//    earlier one is there (otherwise the first Claude chat does) and ask its
//    `dure doctor` what is not ready yet. None of it can fail the install.
//
// One computer at a time: the host holds a lock while it installs. A release
// older than the one installed or running there is refused.
//
// `dure backend check` makes the same refusals without changing the host or
// downloading the payload: it reads the host and the payload's first two
// bytes and last four (an older release's Debian package: its first bytes),
// and says how much room the install needs there and how much is free, and
// whether the install will first ask the host to let the user linger.

const API_VERSION = "dure.backend-install/v1";
const FACTS_DEADLINE_MS = 60_000;
const INSTALL_DEADLINE_MS = 30 * 60_000;
// How long a host told nothing more has to end its script.
const ABANDON_DEADLINE_MS = 10_000;
const ROLLBACK_DEADLINE_MS = 60_000;
// Above the 15 s the command itself takes at most.
const OLDER_BACKEND_DEADLINE_MS = 20_000;
const READINESS_DEADLINE_MS = 20 * 60_000;
const MAX_FACTS_BYTES = 16 * 1024;
const MAX_OUTPUT_BYTES = 1024 * 1024;
// The smallest gzip file: a 10-byte header and an 8-byte trailer.
const GZIP_MIN_BYTES = 18;
// The Debian package's head that holds its control member, as the release
// builds it.
const PACKAGE_HEAD_BYTES = 64 * 1024;
const SOURCE_BUILD_GUIDE = "https://docs.dureai.dev/en/cli-and-automation#add-a-remote-backend";
const SOURCE_BUILD_FALLBACK =
  `To set this host up anyway, build the Dure CLI from source there and run dure backend activate: ${SOURCE_BUILD_GUIDE}`;

const MESSAGES = Object.freeze({
  backend_install_host_is_mac: "dure backend install sets up Linux hosts",
  backend_install_host_unsupported:
    "dure backend install sets up Linux x86_64 and ARM64 hosts with a 64-bit userland",
  backend_install_libc_unsupported: "this release's Linux backend needs glibc",
  backend_install_downgrade_refused: "that host has a newer Dure release, or data from one",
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
  backend_install_lingering_refused:
    "that host ends this user's processes at logout, and only an administrator can let them keep running there",
});

/** Refusals of a host that a source build there can still serve. */
const SOURCE_BUILD_REFUSALS = new Set([
  "backend_install_host_unsupported",
  "backend_install_libc_unsupported",
  "backend_install_disk_insufficient",
  "backend_install_package_unreadable",
]);

class BackendInstallError extends Error {
  constructor(code, { detail, message = MESSAGES[code], refused, cause } = {}) {
    const stated = detail === undefined ? message : `${message}: ${detail}`;
    super(
      SOURCE_BUILD_REFUSALS.has(code) ? `${stated}. ${SOURCE_BUILD_FALLBACK}` : stated,
      { cause },
    );
    this.code = code;
    this.refused = refused;
    this.name = "BackendInstallError";
  }
}

function fail(code, options) {
  throw new BackendInstallError(code, options);
}

function failSsh(exchange) {
  const detail = describeSshFailure(exchange);
  fail("backend_install_ssh_failed", isExplained(exchange)
    ? { message: detail, refused: sshRefusal(exchange) }
    : { detail });
}

function runScript(run, script, deadlineMs, maxResponseBytes = MAX_OUTPUT_BYTES) {
  return run(SSH_STDIN_SHELL, Buffer.from(script, "utf8"), { deadlineMs, maxResponseBytes });
}

/** What a short host script printed; a connection that failed fails. */
async function askHost(run, script) {
  const exchange = await runScript(run, script, FACTS_DEADLINE_MS, MAX_FACTS_BYTES);
  if (exchange?.kind !== "success") {
    failSsh(exchange);
  }
  return exchange.stdout;
}

async function readHostFacts(run) {
  return parseHostFacts(await askHost(run, HOST_FACTS_SCRIPT));
}

/** On a host that ends this user's processes at logout, have it let the user
 * linger first: only then does the backend the install starts leave the
 * install's login, and outlive it. A host that refuses gets nothing. */
async function keepBackendAfterLogout(run, assessed) {
  if (!assessed.stopsAtLogout) return;
  const { lingers, said } = hostLingering(await askHost(run, HOST_LINGERING_SCRIPT));
  if (!lingers) {
    fail("backend_install_lingering_refused", {
      detail: `run ${LINGERING_FIX_COMMAND} on that host once, then try again. Nothing was installed${said ? ` (${said})` : ""}`,
    });
  }
}

/** What a gzip payload of `size` bytes unpacks to, in KiB, from its first two
 * bytes (`head`) and its last four (`trailer`), as the install and
 * `dure backend check` both read it: a gzip member records its unpacked size
 * last (RFC 1952 ISIZE), modulo 4 GiB. A recorded size below the archive's
 * own was cut by that modulo, since no payload compresses so badly; the size
 * is then unknown, and neither goes ahead. */
function unpackedSizeKiB(size, head, trailer) {
  if (
    size < GZIP_MIN_BYTES ||
    head.length !== 2 ||
    head[0] !== 0x1f ||
    head[1] !== 0x8b ||
    trailer.length !== 4
  ) {
    fail("backend_install_package_unreadable", { detail: "not a gzip archive" });
  }
  const unpacked = trailer.readUInt32LE(0);
  if (unpacked < size) {
    fail("backend_install_package_unreadable", {
      detail: "its gzip trailer records less than the archive's own size, so its unpacked size is unknown",
    });
  }
  return Math.ceil(unpacked / 1024);
}

/** The downloaded payload `file`: the bytes to send, and its size as its
 * trailer says once the file is one gzip archive that unpacks to exactly
 * that. The release writes one gzip member; in a file of several, the last
 * trailer gives only the last member's size, which `dure backend check`,
 * reading that trailer alone, cannot tell. */
async function readPayload(file) {
  const fd = openSync(file, "r");
  let size;
  let head;
  let trailer;
  try {
    size = fstatSync(fd).size;
    const read = (bytes, position) =>
      bytes.subarray(0, position < 0 ? 0 : readSync(fd, bytes, 0, bytes.length, position));
    head = read(Buffer.alloc(2), 0);
    trailer = read(Buffer.alloc(4), size - 4);
  } finally {
    closeSync(fd);
  }
  const payloadKiB = unpackedSizeKiB(size, head, trailer);
  const recorded = trailer.readUInt32LE(0);
  let unpacked = 0;
  try {
    for await (const chunk of createReadStream(file).pipe(createGunzip())) {
      unpacked += chunk.length;
      if (unpacked > recorded) break;
    }
  } catch (error) {
    fail("backend_install_package_unreadable", { cause: error, detail: "not a gzip archive" });
  }
  if (unpacked !== recorded) {
    fail("backend_install_package_unreadable", {
      detail: "it is not one gzip member whose trailer gives its unpacked size",
    });
  }
  return { data: { offset: 0, size }, size: { payloadKiB } };
}

/** Release payload `name`'s size, as `readPayload` reads it from the
 * downloaded payload, read here from the payload's first two bytes and last
 * four alone. */
async function releasePayloadSize({ packageVersion, fetchImpl }, name) {
  let size;
  const read = (range) =>
    readReleaseAssetRange({
      version: packageVersion,
      name,
      range: (recorded) => {
        size = recorded;
        return range(recorded);
      },
      ...(fetchImpl === undefined ? {} : { fetchImpl }),
    });
  const head = await read(() => [0, 1]);
  const trailer = await read((recorded) => [recorded - 4, recorded - 1]);
  return { payloadKiB: unpackedSizeKiB(size, head, trailer) };
}

/** The downloaded Debian package `file`: its data member, to send, and its
 * installed size. */
async function readDebPackage(file) {
  try {
    return { data: debDataArchive(file), size: { packageKiB: debInstalledSizeKiB(file) } };
  } catch (error) {
    fail("backend_install_package_unreadable", { cause: error, detail: error?.message });
  }
}

/** Release Debian package `name`'s installed size, as `readDebPackage` reads
 * it from the downloaded package, read here from the package's first bytes
 * alone. */
async function releaseDebPackageSize({ packageVersion, fetchImpl }, name) {
  const read = (bytes) =>
    readReleaseAssetRange({
      version: packageVersion,
      name,
      range: () => [0, bytes - 1],
      ...(fetchImpl === undefined ? {} : { fetchImpl }),
    });
  try {
    let found = debInstalledSizeFromHead(await read(PACKAGE_HEAD_BYTES));
    if (found.needBytes !== undefined) {
      found = debInstalledSizeFromHead(await read(found.needBytes));
    }
    if (found.sizeKiB === undefined) throw new Error("deb_archive_invalid");
    return { packageKiB: found.sizeKiB };
  } catch (error) {
    if (error instanceof ReleaseDownloadError) throw error;
    fail("backend_install_package_unreadable", { cause: error, detail: error?.message });
  }
}

/**
 * What the install takes from a release, newest first: its backend payload,
 * or, in a release from before the payloads (v0.2.131 and older), its Debian
 * package, whose data member carries the same Dure CLI tree. For each: the
 * asset for an architecture, the tar entry of that tree in what is sent, what
 * the downloaded asset gives (`data`, the byte range to send, and `size`, for
 * `installSpace`), and the same size read from the release without
 * downloading it, for `dure backend check`. `reported` gives that size of an
 * asset the host downloaded itself, from the bytes it reports of it; a format
 * without it is always sent from here.
 */
const RELEASE_FORMATS = Object.freeze([
  {
    asset: linuxBackendPayload,
    root: BACKEND_PAYLOAD_ROOT,
    read: readPayload,
    reported: ({ size, head, trailer }) => ({ payloadKiB: unpackedSizeKiB(size, head, trailer) }),
    readRelease: releasePayloadSize,
  },
  {
    asset: linuxDebPackage,
    root: `./${LINUX_DEB_DURE_CLI_PAYLOAD}`,
    read: readDebPackage,
    readRelease: releaseDebPackageSize,
  },
]);

/** `attempt(format, name)` for the newest format whose asset the release
 * publishes for `arch`: an older one only when the release lacks the newer. */
async function withReleaseFormat(arch, version, attempt) {
  for (const [index, format] of RELEASE_FORMATS.entries()) {
    try {
      return await attempt(format, format.asset(arch, version));
    } catch (error) {
      const missing = error instanceof ReleaseDownloadError && error.code === "release_asset_missing";
      if (!missing || index === RELEASE_FORMATS.length - 1) throw error;
    }
  }
}

const RESTORED = "The host's previous Dure commands were restored.";
const KEPT = "The new Dure stays installed there, as its backend is in place already.";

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
  if (said.includes("restored")) return RESTORED;
  if (said.includes("kept")) return KEPT;
  if (said.includes("superseded")) {
    return "Another install there has replaced them since, so they were left as it put them.";
  }
  return "Restoring the host's previous Dure commands failed; run dure backend activate there.";
}

/** What kept the activation from finishing, when that was an older backend on
 * `server`, with the command that shows it there; null for any other failure. */
async function olderBackendInTheWay(run, steps, { server, action }) {
  const command = olderBackendCommand(steps);
  if (command === null) return null;
  let exchange;
  try {
    exchange = await runScript(run, `${command} --json </dev/null 2>/dev/null\n`, OLDER_BACKEND_DEADLINE_MS);
  } catch {
    return null;
  }
  const state = exchange?.kind === "success" ? olderBackendState(exchange.stdout) : null;
  if (state === null) return null;
  const hung = state === "hung";
  return `An older Dure backend on ${server} is still running${hung ? " and doesn't answer" : ""}, ` +
    `so the ${action} didn't finish. To see it${hung ? " and end it" : ""}, run this on ${server}:\n  ${command}`;
}

/** Stream the `data` byte range of `file` to the host and install the
 * payload at its tar entry `root` as run `token`, or put back what was there
 * and fail. The file is opened only once the connection reads it, so one
 * refused before it dials opens nothing. */
async function installOnHost(run, file, data, token, { root, allowDowngrade, ...named }) {
  const archive = Readable.from(
    (async function* () {
      yield* createReadStream(file, { start: data.offset, end: data.offset + data.size - 1 });
    })(),
    { objectMode: false },
  );
  let exchange;
  try {
    exchange = await run(hostInstallCommand(token, { root, allowDowngrade }), archive, {
      deadlineMs: INSTALL_DEADLINE_MS,
      maxResponseBytes: MAX_OUTPUT_BYTES,
    });
  } finally {
    archive.destroy();
  }
  return installOutcome(run, exchange, token, named);
}

/** The build run `token` installed, as its `exchange` ended, or put back what
 * was there and fail. */
async function installOutcome(run, exchange, token, named) {
  const { steps, last } = hostSteps(exchange?.stdout ?? Buffer.alloc(0));
  if (exchange?.kind !== "success") {
    if (exchange?.kind !== "nonzero" || last === undefined) {
      failSsh(exchange);
    }
    const refused = stepRefusal(last, exchange.code);
    if (refused) fail(refused);
    const output = stepOutput(steps, last);
    const failure = output ? `${last} step: ${output}` : `${last} step exited with ${exchange.code}`;
    if (!stepRollsBack(last)) fail("backend_install_host_failed", { detail: failure });
    const undone = await rollBack(run, token);
    const older = last === "activate" ? await olderBackendInTheWay(run, steps, named) : null;
    if (older === null) fail("backend_install_host_failed", { detail: `${failure} ${undone}` });
    fail("backend_install_host_failed", {
      message: undone === RESTORED || undone === KEPT ? older : `${older}\n${undone}`,
    });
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

/** How often `keepAnswersComing` writes. */
const EMPTY_LINE_MS = 2_000;

/**
 * Windows' own ssh sometimes holds back what a command printed, and that it
 * ended, while its input is open and the command never read it: seen in 2 of
 * 100 with 9.5p2. The next byte releases both, so there `input` gets an empty
 * line now and then, which the host's script passes over. Returns what stops it.
 */
export function keepAnswersComing(input, { platform = process.platform, everyMs = EMPTY_LINE_MS } = {}) {
  if (platform !== "win32") return () => {};
  const timer = setInterval(() => input.write("\n"), everyMs);
  return () => clearInterval(timer);
}

/**
 * Have the host download `asset` itself and check what it reports of the file
 * against the release, before it unpacks any of it (#3290). Resolves
 * `{ size, downloadMs, install, abandon }`: `install()` tells the host to go
 * on with that file and resolves the build, and `abandon()` ends a host still
 * waiting, which then removes it. Resolves `{ hostSaid }`, its reason, for a
 * host that can't download, and nothing for an asset no host is asked to.
 * Everything else fails, a file that doesn't match included: that is never a
 * reason to send another.
 */
async function downloadOnHost(run, { format, asset, token, freeKiB, allowDowngrade, onProgress, ...given }) {
  // The package takes less room than it unpacks to, so a host without even
  // that is refused by the exact numbers of the package read here.
  const noRoom = installSpace(freeKiB, { payloadKiB: Math.ceil(asset.size / 1024) }).refusal;
  if (format.reported === undefined || noRoom) return {};
  const began = performance.now();
  onProgress({ stage: "download", name: asset.name, bytes: asset.size, onHost: true });
  const verify = await releaseAssetVerifier(asset, given.release);
  const answer = new PassThrough();
  const stop = new AbortController();
  let report = null;
  let heard = Buffer.alloc(0);
  let exchange;
  const reported = new Promise((resolve) => {
    exchange = run(
      hostDownloadCommand(token, { root: format.root, allowDowngrade, url: asset.url, size: asset.size }),
      answer,
      {
        deadlineMs: HOST_DOWNLOAD_SECONDS * 1_000 + INSTALL_DEADLINE_MS,
        maxResponseBytes: MAX_OUTPUT_BYTES,
        signal: stop.signal,
        onStdout: (chunk) => {
          if (report !== null) return;
          heard = Buffer.concat([heard, chunk]);
          report = hostDownloadReport(heard);
          if (report !== null) resolve();
        },
      },
    );
  });
  const stopLines = keepAnswersComing(answer);
  try {
    await Promise.race([reported, exchange]);
  } finally {
    stopLines();
  }
  if (report === null) {
    const ended = await exchange;
    const hostSaid = hostCannotDownload(ended);
    if (hostSaid !== null) return { hostSaid };
    if (ended?.kind !== "success") await installOutcome(run, ended, token, given.named);
    fail("backend_install_host_failed", { detail: "the host did not report the package it downloaded" });
  }
  const abandon = async () => {
    if (answer.writableEnded) return;
    answer.end();
    const timer = setTimeout(() => stop.abort(), ABANDON_DEADLINE_MS);
    await exchange.catch(() => {});
    clearTimeout(timer);
  };
  try {
    verify(report);
    return {
      size: format.reported(report),
      downloadMs: Math.round(performance.now() - began),
      install: async () => {
        answer.end(`${token}\n`);
        return installOutcome(run, await exchange, token, given.named);
      },
      abandon,
    };
  } catch (error) {
    await abandon();
    throw error;
  }
}

/** Download release `asset` here and verify it, for `install()` to send
 * to a host that could not download it itself, as it `hostSaid`. Resolves what
 * `downloadOnHost` does. */
async function downloadHere(run, { format, asset, token, directory, allowDowngrade, onProgress, hostSaid, ...given }) {
  // The install line says how long this took, not the host's try too (#3099).
  let began;
  const { name } = asset;
  const { file } = await downloadVerifiedReleaseAsset({
    asset,
    directory,
    onStart: ({ size }) => {
      began = performance.now();
      onProgress({ stage: "download", name, bytes: size, ...(hostSaid === undefined ? {} : { hostSaid }) });
    },
    ...given.release,
  });
  const downloadMs = Math.round(performance.now() - began);
  const { data, size } = await format.read(file);
  return {
    size,
    downloadMs,
    install: () =>
      installOnHost(run, file, data, token, { root: format.root, allowDowngrade, ...given.named }),
    abandon: () => {},
  };
}

/** What the host removed and still misses. A connection that ends here, or is
 * refused before it dials, leaves the install in place, so it is reported as
 * an unfinished check. */
async function finishOnHost(run, token) {
  const unfinished = (incomplete) => ({ checked: false, missing: [], incomplete });
  let exchange;
  try {
    exchange = await runScript(run, hostReadinessScript(token), READINESS_DEADLINE_MS);
  } catch (error) {
    return { cleanup: null, readiness: unfinished(error?.code ?? "unavailable") };
  }
  const { steps } = hostSteps(exchange?.stdout ?? Buffer.alloc(0));
  const missing = exchange?.kind === "success" ? hostReadiness(steps) : null;
  return {
    cleanup: hostReleaseCleanup(steps),
    readiness:
      missing === null ? unfinished(exchange?.kind ?? "unavailable") : { checked: true, missing },
  };
}

/**
 * Read an opened host, have this CLI's release for it downloaded and verify
 * it, then let `stream` put it on the host (`stream(install)` runs
 * `install()`, which unpacks the package there and activates it). Refusals all
 * come before the host unpacks or is sent a byte. A failure names the `server`
 * and the `action` the person asked for.
 */
async function installRelease(
  host,
  { packageVersion, allowDowngrade, downgradeFlag, fetchImpl, publicKey, temporaryRoot, onProgress, server, action },
  stream = (install) => install(),
) {
  const assessed = assessHost(await readHostFacts(host.run), {
    packageVersion,
    allowDowngrade,
    downgradeFlag,
  });
  if (assessed.refusal) fail(assessed.refusal.code, { detail: assessed.refusal.detail });
  // Names this run on the host, so its rollback and checks act on its own
  // backup only.
  const token = randomBytes(16).toString("hex");
  const directory = mkdtempSync(join(temporaryRoot, "dure-backend-install-"));
  let ready;
  try {
    const asset = await withReleaseFormat(assessed.arch, packageVersion, async (format, name) => {
      const release = {
        ...(fetchImpl === undefined ? {} : { fetchImpl }),
        ...(publicKey === undefined ? {} : { publicKey }),
      };
      const asset = await readReleaseAsset({ version: packageVersion, name, ...release });
      const given = {
        format, asset, token, directory, allowDowngrade, onProgress, release,
        freeKiB: assessed.freeKiB, named: { server, action },
      };
      const there = await downloadOnHost(host.run, given);
      ready = there.install === undefined
        ? await downloadHere(host.run, { ...given, hostSaid: there.hostSaid })
        : there;
      return asset;
    });
    const { refusal: noRoom } = installSpace(assessed.freeKiB, ready.size);
    if (noRoom) fail(noRoom.code, { detail: noRoom.detail });
    await keepBackendAfterLogout(host.run, assessed);
    onProgress({ stage: "install", name: asset.name, bytes: asset.size, downloadMs: ready.downloadMs });
    const build = await stream(ready.install);
    return { assessed, asset, build, token };
  } finally {
    await ready?.abandon();
    rmSync(directory, { recursive: true, force: true });
  }
}

/** Pin the backend now running, then have the host remove the releases it no
 * longer uses and say what it still misses. */
async function reportInstall(kind, host, { assessed, asset, build, token }, { packageVersion, onProgress }) {
  onProgress({ stage: "connect" });
  const added = await host.pin();
  onProgress({ stage: "check" });
  const { cleanup, readiness } = await finishOnHost(host.run, token);
  return {
    schemaVersion: 1,
    apiVersion: API_VERSION,
    kind,
    hostId: added.hostId,
    ...(added.hostName ? { hostName: added.hostName } : {}),
    ...(added.hostLinked === undefined ? {} : { hostLinked: added.hostLinked }),
    release: { version: packageVersion, package: asset.name, sha256: asset.sha256 },
    previousRelease: assessed.runningVersion ?? assessed.installedVersion,
    cli: { buildId: build.buildId },
    cleanup,
    readiness,
    replaced: added.replaced,
    profile: added.profile,
    ...(kind === "dure.backend.install" && { removalPausedSchedules: await removalPausedSchedules(host) }),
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
    reportInstall("dure.backend.install", host, await installRelease(host, {
      ...options, server: request.hostId, action: "install",
    }), options),
  );
}

/**
 * Whether `installSshBackend` would install this CLI's release on the host:
 * the same refusals before the download, and the room it needs there,
 * without changing the host or downloading the payload. Resolves a report
 * with `refusal` null when it would, and the refusal otherwise.
 * `stopsAtLogout` says the install will first ask the host to let the user
 * linger, which a host may refuse; only asking tells.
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
      ...(host.hostName ? { hostName: host.hostName } : {}),
      release: { version: options.packageVersion },
      space: null,
      stopsAtLogout: false,
      refusal: null,
    };
    const refused = (refusal) => {
      const error = new BackendInstallError(refusal.code, { detail: refusal.detail });
      return { code: error.code, message: error.message };
    };
    if (assessed.refusal) return { ...report, refusal: refused(assessed.refusal) };
    const { name, size } = await withReleaseFormat(
      assessed.arch,
      options.packageVersion,
      async (format, name) => ({ name, size: await format.readRelease(options, name) }),
    );
    const space = installSpace(assessed.freeKiB, size);
    return {
      ...report,
      release: { version: options.packageVersion, package: name },
      space: {
        neededBytes: space.neededKiB * 1024,
        freeBytes: assessed.freeKiB === null ? null : assessed.freeKiB * 1024,
      },
      stopsAtLogout: assessed.stopsAtLogout,
      refusal: space.refusal ? refused(space.refusal) : null,
    };
  });
}

export function formatBackendInstallCheckReport({ hostId, hostName, release, space, stopsAtLogout, refusal }) {
  const host = formatAppSshHostLabel({ id: hostId, name: hostName });
  const megabytes = (bytes) => `${Math.ceil(bytes / (1024 * 1024))} MB`;
  const room =
    space === null
      ? []
      : [
          `  needs ${megabytes(space.neededBytes)} there; ${
            space.freeBytes === null ? "its free space is unknown" : `${megabytes(space.freeBytes)} free`
          }`,
        ];
  const lingering = stopsAtLogout
    ? [
        `  that host ends this user's processes at logout: the install first asks it to let this user linger, which some hosts leave to an administrator (${LINGERING_FIX_COMMAND})`,
      ]
    : [];
  return [
    refusal === null
      ? `Dure ${release.version} can be installed on SSH host ${host}`
      : `Dure ${release.version} can't be installed on SSH host ${host}: ${refusal.message}`,
    ...room,
    ...lingering,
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
    const { alias, host: address } = host.profile.transport;
    const installed = await installRelease(host, {
      ...options, server: alias ?? address, action: "update",
    }, async (install) => {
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
      ? { code: error.code, message: error.message, ...error.refused }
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
  const count = report.removalPausedSchedules?.count ?? 0;
  const hostLabel = formatAppSshHostLabel({ id: report.hostId, name: report.hostName });
  const where = update ? `${report.destination}, the backend of ${id}` : `SSH host ${hostLabel}`;
  const host = update ? id : hostLabel;
  // What that did to the agents of the release it had (#3099).
  const agents =
    previous === ""
      ? []
      : [
          [
            `${BACKEND_REPLACEMENT_EFFECT[0].toUpperCase()}${BACKEND_REPLACEMENT_EFFECT.slice(1)}.`,
            ...backendReplacementLimits(report.previousRelease),
          ].join(" "),
        ];
  return [
    `${update ? "Updated" : "Installed"} Dure ${report.release.version} (${report.cli.buildId}) on ${where}${previous}`,
    `  package: ${report.release.package} sha256:${report.release.sha256}`,
    `${report.replaced ? "Refreshed" : "Added"} backend profile ${id}`,
    ...hostLinkLines(report),
    `  backend: ${expected.backendId}@${shortId(expected.generation)}`,
    ...agents,
    ...(report.cleanup === null ? [] : releaseCleanupLines(report.cleanup, { there: true })),
    ...readinessLines(report.readiness, host, update ? "update" : "install"),
    `Use it with --backend ${id}, for example: dure runs list --backend ${id}`,
    providerSignInNext(id),
    ...(count === 0 ? [] : [count === 1
      ? "1 schedule from before is paused. Turn it on again in Automations."
      : `${count} schedules from before are paused. Turn them on again in Automations.`]),
  ].join("\n");
}
