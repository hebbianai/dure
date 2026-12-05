import { createReadStream, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  backendProfileAddErrorReport,
  withRegisteredSshHost,
} from "./backend-profile-add.mjs";
import { SSH_STDIN_SHELL } from "./backend-transport.mjs";
import { debDataArchive } from "./deb-archive.mjs";
import { LINUX_DEB_DURE_CLI_PAYLOAD, linuxDebPackage } from "./release-assets.mjs";
import {
  ReleaseDownloadError,
  downloadVerifiedReleaseAsset,
} from "./release-download.mjs";

// `dure backend install`: set up the Dure backend of this CLI's release on a
// registered Linux SSH host, then pin its profile like `dure profiles add`.
// The host gets the CLI payload the release's Linux package carries, verified
// here before any byte leaves this machine, and installs it the way a source
// install does: `dure install --global`, then `dure backend activate`. The
// host then downloads its Claude chat runtime and reports, through
// `dure doctor`, anything its agents still miss.
// Running it again installs this CLI's release again, which is how an
// app-less host follows an update.

const API_VERSION = "dure.backend-install/v1";
const PLATFORM_DEADLINE_MS = 15_000;
const INSTALL_DEADLINE_MS = 30 * 60_000;
const MAX_PLATFORM_BYTES = 4 * 1024;
const MAX_INSTALL_OUTPUT_BYTES = 1024 * 1024;
const MAX_FAILURE_DETAIL_CHARS = 800;

/** `uname -m` values, by the architecture names release packages use. */
const LINUX_ARCHITECTURES = Object.freeze({
  x86_64: "x86_64",
  amd64: "x86_64",
  aarch64: "aarch64",
  arm64: "aarch64",
});

const STEP_MARKER = "dure-backend-install step ";

/**
 * Steps the host runs in order, each with `set -e`. The tarball arrives on
 * stdin. Every step names itself first, so a failure is reported with the
 * step it stopped in and what that step printed.
 */
const HOST_STEPS = Object.freeze([
  {
    name: "extract",
    commands: [`tar -xzf - -C "$staging" ./${LINUX_DEB_DURE_CLI_PAYLOAD} 2>&1`],
  },
  {
    name: "install",
    commands: [
      `payload="$staging/${LINUX_DEB_DURE_CLI_PAYLOAD}/current"`,
      '"$payload/bin/node" "$payload/bin/dure.mjs" install --global --json </dev/null 2>&1',
    ],
  },
  {
    name: "activate",
    commands: ['"$HOME/.local/bin/dure" backend activate --json </dev/null 2>&1'],
  },
  // The backend runs from here on. What follows only reports or prefetches,
  // so a failure there is named in the readiness report instead.
  {
    name: "prepare",
    commands: ['"$HOME/.local/bin/dure" backend prepare --json </dev/null 2>&1 || true'],
  },
  {
    name: "check",
    commands: ['"$HOME/.local/bin/dure" doctor --json </dev/null 2>&1 || true'],
  },
]);

/**
 * One line for `/bin/sh -c '…'`, which the host's login shell passes on
 * unchanged: it has no single quote, backslash or newline. The staging
 * directory lives under the home, not a possibly noexec /tmp.
 */
export const HOST_INSTALL_SCRIPT = [
  "set -eu",
  "umask 022",
  'mkdir -p "$HOME/.cache"',
  'staging=$(mktemp -d "$HOME/.cache/dure-backend-install.XXXXXX")',
  'cleanup() { rm -rf "$staging"; }',
  "trap cleanup EXIT",
  'trap "exit 129" HUP INT TERM',
  ...HOST_STEPS.flatMap((step) => [`echo "${STEP_MARKER}${step.name}"`, ...step.commands]),
].join("; ");

const HOST_INSTALL_COMMAND = `/bin/sh -c '${HOST_INSTALL_SCRIPT}'`;

const MESSAGES = Object.freeze({
  backend_install_host_unsupported:
    "dure backend install sets up Linux x86_64 and ARM64 hosts",
  backend_install_ssh_failed:
    "the connection to that SSH host failed while installing; run the command again",
  backend_install_package_unreadable:
    "the release's Linux package has an unexpected layout; nothing was installed",
  backend_install_host_failed: "installing the Dure backend on that SSH host failed",
});

class BackendInstallError extends Error {
  constructor(code, { detail, cause } = {}) {
    super(detail === undefined ? MESSAGES[code] : `${MESSAGES[code]}: ${detail}`, { cause });
    this.code = code;
    this.name = "BackendInstallError";
  }
}

function fail(code, options) {
  throw new BackendInstallError(code, options);
}

/** The release package architecture of the host, from `uname`. */
async function hostArchitecture(run) {
  const exchange = await run(SSH_STDIN_SHELL, Buffer.from("uname -s\nuname -m\n", "utf8"), {
    deadlineMs: PLATFORM_DEADLINE_MS,
    maxResponseBytes: MAX_PLATFORM_BYTES,
  });
  if (exchange?.kind !== "success") {
    fail("backend_install_ssh_failed", { detail: exchange?.kind ?? "unavailable" });
  }
  const [system = "", machine = ""] = exchange.stdout.toString("utf8").trim().split(/\s+/);
  const arch = system === "Linux" ? LINUX_ARCHITECTURES[machine] : undefined;
  if (arch === undefined) {
    fail("backend_install_host_unsupported", {
      detail:
        system === "Darwin"
          ? "that host is a Mac; install the Dure app there and open it"
          : `that host is ${`${system} ${machine}`.trim() || "unknown"}`,
    });
  }
  return arch;
}

/** The JSON document a step printed, around any warning lines on stderr. */
function stepDocument(lines = []) {
  const text = lines.join("\n");
  const start = text.indexOf("{");
  const end = text.lastIndexOf("}");
  if (start < 0 || end < start) return null;
  try {
    return JSON.parse(text.slice(start, end + 1));
  } catch {
    return null;
  }
}

/** Every host dependency that is not ready, from `dure doctor` with the fresher
 * entries `dure backend prepare` reported in its place. */
function hostReadiness(steps) {
  const entries = new Map();
  for (const step of ["check", "prepare"]) {
    const dependencies = stepDocument(steps.get(step))?.dependencies;
    for (const dependency of Array.isArray(dependencies) ? dependencies : []) {
      if (typeof dependency?.id === "string") entries.set(dependency.id, dependency);
    }
  }
  if (entries.size === 0) return { checked: false, missing: [] };
  const missing = [...entries.values()]
    .filter((dependency) => dependency.ok !== true)
    .map((dependency) => ({
      id: dependency.id,
      label: typeof dependency.label === "string" ? dependency.label : dependency.id,
      state: typeof dependency.state === "string" ? dependency.state : null,
      fixCommand: typeof dependency.fixCommand === "string" ? dependency.fixCommand : null,
      guidance: typeof dependency.guidance === "string" ? dependency.guidance : null,
    }));
  return { checked: true, missing };
}

function printable(lines) {
  // Keep what a person can read; drop terminal control sequences.
  const text = lines
    .join("\n")
    .replace(/[\u0000-\u0008\u000b-\u001f\u007f]/g, "")
    .trim();
  return text.length > MAX_FAILURE_DETAIL_CHARS
    ? `…${text.slice(-MAX_FAILURE_DETAIL_CHARS)}`
    : text;
}

/** What the host printed, split by step. */
function hostInstallSteps(stdout) {
  const steps = new Map();
  let current;
  for (const line of stdout.toString("utf8").split("\n")) {
    if (line.startsWith(STEP_MARKER)) {
      current = line.slice(STEP_MARKER.length).trim();
      steps.set(current, []);
    } else if (current !== undefined) {
      steps.get(current).push(line);
    }
  }
  return { steps, last: current };
}

/** The host's installed build, running backend and readiness, or the step that failed. */
export function hostInstallOutcome(exchange) {
  const { steps, last } = hostInstallSteps(exchange.stdout);
  if (exchange.kind !== "success") {
    if (exchange.kind !== "nonzero" || last === undefined) {
      fail("backend_install_ssh_failed", { detail: exchange.kind });
    }
    const output = printable(steps.get(last));
    fail("backend_install_host_failed", {
      detail: output ? `${last} step: ${output}` : `${last} step exited with ${exchange.code}`,
    });
  }
  const installed = stepDocument(steps.get("install"));
  const activated = stepDocument(steps.get("activate"));
  if (
    typeof installed?.buildId !== "string" ||
    activated?.status !== "ready" ||
    typeof activated.authority?.generation !== "string"
  ) {
    fail("backend_install_host_failed", { detail: "the host did not report a running backend" });
  }
  return {
    buildId: installed.buildId,
    generation: activated.authority.generation,
    readiness: hostReadiness(steps),
  };
}

function dataArchive(file) {
  try {
    return debDataArchive(file);
  } catch (error) {
    fail("backend_install_package_unreadable", { cause: error, detail: error?.message });
  }
}

/**
 * Install this CLI's release on one registered app SSH host and pin its
 * profile. `onProgress` hears each stage, since the package is large.
 */
export async function installSshBackend(
  request,
  {
    packageVersion,
    fetchImpl,
    publicKey,
    temporaryRoot = tmpdir(),
    onProgress = () => {},
    ...hostDependencies
  },
) {
  return withRegisteredSshHost(request, hostDependencies, async (host) => {
    const arch = await hostArchitecture(host.run);
    const debPackage = linuxDebPackage(arch, packageVersion);
    const directory = mkdtempSync(join(temporaryRoot, "dure-backend-install-"));
    try {
      onProgress({ stage: "download", name: debPackage });
      const asset = await downloadVerifiedReleaseAsset({
        version: packageVersion,
        name: debPackage,
        directory,
        ...(fetchImpl === undefined ? {} : { fetchImpl }),
        ...(publicKey === undefined ? {} : { publicKey }),
      });
      const data = dataArchive(asset.file);
      onProgress({ stage: "install", name: asset.name, sha256: asset.sha256 });
      const archive = createReadStream(asset.file, {
        start: data.offset,
        end: data.offset + data.size - 1,
      });
      let exchange;
      try {
        exchange = await host.run(HOST_INSTALL_COMMAND, archive, {
          deadlineMs: INSTALL_DEADLINE_MS,
          maxResponseBytes: MAX_INSTALL_OUTPUT_BYTES,
        });
      } finally {
        archive.destroy();
      }
      const installed = hostInstallOutcome(exchange);
      onProgress({ stage: "connect" });
      const added = await host.pin();
      return {
        schemaVersion: 1,
        apiVersion: API_VERSION,
        kind: "dure.backend.install",
        hostId: added.hostId,
        release: { version: packageVersion, package: asset.name, sha256: asset.sha256 },
        cli: { buildId: installed.buildId },
        readiness: installed.readiness,
        replaced: added.replaced,
        profile: added.profile,
      };
    } finally {
      rmSync(directory, { recursive: true, force: true });
    }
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

function readinessLines({ checked, missing }, hostId) {
  if (!checked) return [`The host could not report what else its agents need; run dure doctor on ${hostId}.`];
  if (missing.length === 0) return ["Nothing else is missing on the host."];
  return [
    `Still missing on ${hostId} (run the commands there):`,
    ...missing.map((item) => `  ✗ ${item.label} — ${item.guidance ?? item.fixCommand ?? item.state}`),
  ];
}

export function formatBackendInstallReport(report) {
  const { id, expected } = report.profile;
  return [
    `Installed Dure ${report.release.version} (${report.cli.buildId}) on SSH host ${report.hostId}`,
    `  package: ${report.release.package} sha256:${report.release.sha256}`,
    `${report.replaced ? "Refreshed" : "Added"} backend profile ${id}`,
    `  backend: ${expected.backendId}@${expected.generation}`,
    ...readinessLines(report.readiness, report.hostId),
    `Use it with --backend ${id}, for example: dure runs list --backend ${id}`,
  ].join("\n");
}
