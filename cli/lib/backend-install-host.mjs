import {
  ACTIVATE_COMMAND,
  BOOT_SERVICE_SCRIPT,
  bootServiceDependency,
} from "./backend-boot-service.mjs";
import { quoteArgument } from "./dure-command-line.mjs";
import {
  DEFINE_ENABLE_LINGERING,
  LINGERING_STATE,
  LOGOUT_FACTS_SCRIPT,
  stopsAtLogout,
} from "./host-lingering.mjs";
import { integrationCommand } from "./integration-commands-help.mjs";
import { INSTALLABLE_PROVIDERS } from "./orchestration-integration-target.mjs";
import { comparePackageVersions } from "./package-version.mjs";

// What `dure backend install` runs on the host and how it reads the answers.
// Every script is fixed text. What the host prints is data: each string is
// cleaned of control characters before it reaches a report or a terminal.

const STEP_MARKER = "dure-backend-install step ";
/** Where the install puts the program files, as the host's shell expands it. */
export const INSTALL_ROOT = "$HOME/.local/share/hebbian-ide-cli";
/** Where its global commands are linked. */
export const COMMAND_FOLDER = "$HOME/.local/bin";
/** What the name of everything the install keeps in the cache begins with. */
export const INSTALL_CACHE = "$HOME/.cache/dure-backend-install";
const ROLLBACK = `${INSTALL_CACHE}-rollback`;
/** Where an install keeps what it replaced, in the host user's home. */
export const HOST_INSTALL_BACKUP = ROLLBACK.slice("$HOME/".length);
/** Held while one computer installs or updates the host, so another can't
 * interleave with it. The install, its rollback and the readiness check that
 * follows each hold it, and the rollback and the check act only on the run
 * that wrote the backup, by the token the client gave it. */
export const HOST_LOCK = `${INSTALL_CACHE}.lock`;
const RUN_TOKEN = /^[0-9a-f]{32}$/;
/** A tar entry the install unpacks: relative path segments, nothing the
 * host's shell would read. */
const PAYLOAD_ENTRY = /^(\.\/)?[A-Za-z0-9_-][A-Za-z0-9._-]*(\/[A-Za-z0-9_-][A-Za-z0-9._-]*)*$/;
/** How the install's lock step exits while another computer holds the host
 * lock. flock's own errors exit otherwise, and read as a plain failure. */
export const HOST_BUSY_EXIT = 75;
/** How the install's download step exits when this host can't get the package
 * from its address, or lacks a program for it, after the reason: only then is
 * it sent from the client. */
const HOST_CANNOT_DOWNLOAD_EXIT = 76;
/** How long the host's download may take. */
export const HOST_DOWNLOAD_SECONDS = 600;
/** What the host may download: a plain HTTPS address, nothing its shell or
 * curl would read as more. */
const PACKAGE_ADDRESS = /^https:\/\/[A-Za-z0-9.-]+\/[A-Za-z0-9._/-]+$/;
/** What each script that follows the install starts with: its run, then the
 * lock, which it waits for while another computer installs. */
function lockedFor(token, waitSeconds) {
  if (!RUN_TOKEN.test(token ?? "")) throw new Error("backend_install_run_invalid");
  return `run=${token}
mkdir -p "$HOME/.cache"
exec 9>"${HOST_LOCK}"
flock -w ${waitSeconds} 9 || exit 1`;
}
/** How often the activate step asks again while the backend answers
 * `recovering`, and how long it rests in between: a staged backend that is
 * still migrating the store answers later than activate waits (#1751). */
const ACTIVATE_TRIES = 10;
const ACTIVATE_REST_SECONDS = 3;
const RELEASE_VERSION = /^(0|[1-9]\d{0,8})\.(0|[1-9]\d{0,8})\.(0|[1-9]\d{0,8})$/;
const MAX_TEXT_CHARS = 800;
/** Host words quoted after our own sentence, which must not be cut off. */
const MAX_QUOTED_CHARS = 400;
const MAX_PATH_CHARS = 4_096;
const CONTROL = /[\u0000-\u001f\u007f-\u009f‎‏‪-‮⁦-⁩]/g;
const CONTROL_BUT_LINES = /[\u0000-\u0008\u000b-\u001f\u007f-\u009f‎‏‪-‮⁦-⁩]/g;

/** The newest glibc symbol the Linux packages' native executables need:
 * GLIBC_2.34 for the control plane and the Claude process relay (Node needs
 * 2.28; Hmux is static). They build on Ubuntu 22.04, which has 2.35. */
const MINIMUM_GLIBC = Object.freeze([2, 34]);

/** `uname -m` values, by the architecture names release packages use. */
const LINUX_ARCHITECTURES = Object.freeze({
  x86_64: "x86_64",
  amd64: "x86_64",
  aarch64: "aarch64",
  arm64: "aarch64",
});

/** The commands `dure install --global` links into the program files. */
export const GLOBAL_COMMANDS = Object.freeze(["dure", "dure-control-plane", "hebbian-ade", "hebbian-ide"]);

/** Commands and pointers `dure install --global` replaces. The install keeps
 * what was there, so a failed activation can put it back. */
const REPLACED_PATHS = Object.freeze([
  ...GLOBAL_COMMANDS.map((name) => `${COMMAND_FOLDER}/${name}`),
  `${INSTALL_ROOT}/current`,
  `${INSTALL_ROOT}/bin/dure`,
  `${INSTALL_ROOT}/launcher/dure.mjs`,
]);

/** Host text a person can read: no control characters, bounded. */
export function hostText(value, { lines = false, maxChars = MAX_TEXT_CHARS } = {}) {
  if (typeof value !== "string") return null;
  const cleaned = value.replace(lines ? CONTROL_BUT_LINES : CONTROL, lines ? "" : " ").trim();
  return cleaned.length > maxChars ? `…${cleaned.slice(-maxChars)}` : cleaned;
}

/** Read-only facts, printed as `key=value` lines; nothing on the host changes. */
export const HOST_FACTS_SCRIPT = `# dure-backend-install facts
printf 'system=%s\\n' "$(uname -s)"
printf 'machine=%s\\n' "$(uname -m)"
printf 'longBit=%s\\n' "$(getconf LONG_BIT 2>/dev/null)"
printf 'libc=%s\\n' "$( (getconf GNU_LIBC_VERSION 2>/dev/null || ldd --version 2>&1) | head -n 1)"
printf 'freeKiB=%s\\n' "$(df -Pk "$HOME" 2>/dev/null | awk 'NR == 2 { print $4 }')"
printf 'flock=%s\\n' "$(command -v flock)"
if [ -x "$HOME/.local/bin/dure" ]; then
  printf 'installed=%s\\n' "$("$HOME/.local/bin/dure" --version --json </dev/null 2>/dev/null | tr -d '\\n')"
fi
if [ -r "$HOME/.dure/backend/control-plane.json" ]; then
  printf 'running=%s\\n' "$(sed -n 's|.*"controlPlaneIdentity":{"executablePath":"\\([^"]*\\)".*|\\1|p' "$HOME/.dure/backend/control-plane.json" | head -n 1)"
fi
${LOGOUT_FACTS_SCRIPT}`;

export function parseHostFacts(stdout) {
  const facts = {};
  for (const line of stdout.toString("utf8").split("\n")) {
    const separator = line.indexOf("=");
    if (separator > 0) facts[line.slice(0, separator)] = hostText(line.slice(separator + 1));
  }
  return facts;
}

const isFact = (line) => /^[A-Za-z]+=/.test(line);

/** A script's `key=value` facts, and what else it printed, quoted for a
 * person: what the host said about the facts. */
function factsAndSaid(lines) {
  return {
    facts: parseHostFacts(lines.filter(isFact).join("\n")),
    said: hostText(lines.filter((line) => !isFact(line)).join("\n"), { maxChars: MAX_QUOTED_CHARS }),
  };
}

function installedVersion(text) {
  try {
    const version = JSON.parse(text ?? "")?.packageVersion;
    return RELEASE_VERSION.test(version ?? "") ? version : null;
  } catch {
    return null;
  }
}

/** The release of the backend running there, from its executable's path in
 * the install root (`versions/<release>+<build>/bin/dure-control-plane`). */
function runningVersion(executablePath) {
  const version = /\/versions\/([^/+]+)\+[^/]+\/bin\/dure-control-plane$/.exec(executablePath ?? "")?.[1];
  return RELEASE_VERSION.test(version ?? "") ? version : null;
}

/** The newer of two releases, either of which may be unknown. */
function newerRelease(left, right) {
  if (left === null || right === null) return left ?? right;
  return comparePackageVersions(left, right) >= 0 ? left : right;
}

function refusal(code, detail) {
  return { refusal: { code, detail } };
}

/** The pointer to the release a host runs, as its shell expands it: there
 * while a release is activated. */
export const ACTIVE_RELEASE = `${INSTALL_ROOT}/current`;

/**
 * Whether this release can go on the host: Linux on x86_64 or ARM64 with a
 * 64-bit userland, glibc of at least MINIMUM_GLIBC and `flock`, and no newer
 * release installed or running unless the caller allows a downgrade, which
 * the refusal says `downgradeFlag` does when there is one. Returns
 * `{ arch, installedVersion, runningVersion, freeKiB, stopsAtLogout }` or
 * `{ refusal: { code, detail } }`; `stopsAtLogout` says the backend would
 * stop with the login that starts it unless the user lingers.
 */
export function assessHost(
  facts,
  { packageVersion, allowDowngrade = false, downgradeFlag = "--allow-downgrade" },
) {
  const system = facts.system ?? "";
  const machine = facts.machine ?? "";
  if (system === "Darwin") {
    return refusal("backend_install_host_is_mac", "install the Dure app on that Mac and open it");
  }
  const arch = system === "Linux" ? LINUX_ARCHITECTURES[machine] : undefined;
  if (arch === undefined) {
    return refusal(
      "backend_install_host_unsupported",
      `that host is ${`${system} ${machine}`.trim() || "an unknown system"}`,
    );
  }
  const libc = facts.libc ?? "";
  const glibc = /(?:glibc|gnu libc)\D*(\d+)\.(\d+)/i.exec(libc);
  if (glibc === null) {
    return refusal(
      "backend_install_libc_unsupported",
      /musl/i.test(libc) ? "that host uses musl libc" : `that host's C library is ${libc || "unknown"}`,
    );
  }
  const version = [Number(glibc[1]), Number(glibc[2])];
  if (version[0] * 1000 + version[1] < MINIMUM_GLIBC[0] * 1000 + MINIMUM_GLIBC[1]) {
    return refusal(
      "backend_install_libc_unsupported",
      `that host has glibc ${version.join(".")}; Dure needs ${MINIMUM_GLIBC.join(".")} or later`,
    );
  }
  if (facts.longBit !== "64") {
    return refusal(
      "backend_install_host_unsupported",
      `that host runs a ${facts.longBit || "non-64"}-bit userland on its ${machine} kernel`,
    );
  }
  if (!facts.flock) {
    return refusal(
      "backend_install_host_unsupported",
      "that host has no flock, which keeps two computers from installing there at once",
    );
  }
  const installed = installedVersion(facts.installed);
  const running = runningVersion(facts.running);
  const newest = newerRelease(installed, running);
  if (newest !== null && comparePackageVersions(newest, packageVersion) > 0 && !allowDowngrade) {
    const anyway = downgradeFlag ? `; pass ${downgradeFlag} to install ${packageVersion} there anyway` : "";
    return refusal(
      "backend_install_downgrade_refused",
      // A removed backend leaves its data, and the record of what it ran.
      `that host ${installed === null ? "last ran" : "has"} Dure ${newest}, newer than this computer's ${packageVersion}${anyway}`,
    );
  }
  const freeKiB = /^\d{1,15}$/.test(facts.freeKiB ?? "") ? Number(facts.freeKiB) : null;
  return {
    arch,
    installedVersion: installed,
    runningVersion: running,
    freeKiB,
    stopsAtLogout: stopsAtLogout(facts),
  };
}

/** Room the backend takes beside the payload when it first starts: its
 * store, logs and the backup of the commands the install replaces. */
const BACKEND_MARGIN_KIB = 64 * 1024;

/** Room to install, by what the release's asset says it unpacks to. A backend
 * payload (`payloadKiB`, its unpacked size) needs room to stage it beside its
 * installed copy, with a margin; the Claude chat runtime is not counted: a host
 * without room for it still gets its backend, and the readiness report says what
 * the first Claude chat will need. A release from before
 * the payloads gives its Debian package's installed size (`packageKiB`) and
 * needs twice that, as it always did. Answers `neededKiB`, and a `refusal`
 * when the host's home has less free, or did not say how much. The install
 * refuses with it; `dure backend check` reports both. */
export function installSpace(freeKiB, { payloadKiB, packageKiB }) {
  if ((payloadKiB === undefined) === (packageKiB === undefined)) {
    throw new Error("backend_install_size_invalid");
  }
  const neededKiB = payloadKiB === undefined ? 2 * packageKiB : 2 * payloadKiB + BACKEND_MARGIN_KIB;
  if (freeKiB !== null && freeKiB >= neededKiB) return { neededKiB, refusal: null };
  const megabytes = (kibibytes) => Math.ceil(kibibytes / 1024);
  return {
    neededKiB,
    refusal: {
      code: "backend_install_disk_insufficient",
      detail:
        freeKiB === null
          ? "the host did not report the free space in its home"
          : `the host's home has ${megabytes(freeKiB)} MB free; installing needs ${megabytes(neededKiB)} MB`,
    },
  };
}

/**
 * Steps the host runs in order, under `set -e`: INSTALL_STEPS with a gzip tar
 * on stdin that holds the Dure CLI payload at the tar entry `$2`, or
 * DOWNLOAD_STEPS with one it downloads itself. Each step names itself first, so
 * a failure names the step and what it printed. Steps that `rollsBack` can change the global commands;
 * a failure there restores what `backup` kept. A step with a `refusal` is
 * refused with its code when it exits with its exit, instead of failing.
 */
const LOCK_STEP = Object.freeze({
  name: "lock",
  rollsBack: false,
  refusal: { exit: HOST_BUSY_EXIT, code: "backend_install_host_busy" },
  commands: [`exec 9>"${HOST_LOCK}"`, `flock -n -E ${HOST_BUSY_EXIT} 9`],
});

/** The steps once the payload is unpacked in the staging folder. */
const UNPACKED_STEPS = Object.freeze([
  {
    name: "backup",
    rollsBack: false,
    commands: [
      `rm -rf "${ROLLBACK}" 9>&-`,
      `mkdir -p "${ROLLBACK}" 9>&-`,
      `echo "$1" > "${ROLLBACK}/run"`,
      "i=0",
      `for path in ${REPLACED_PATHS.map((path) => `"${path}"`).join(" ")}; do i=$((i + 1)); echo "$path" >> "${ROLLBACK}/paths"; if [ -e "$path" ] || [ -L "$path" ]; then cp -P "$path" "${ROLLBACK}/$i" 9>&-; fi; done`,
    ],
  },
  {
    name: "install",
    rollsBack: true,
    commands: [
      'payload="$staging/$2/current"',
      '"$payload/bin/node" "$payload/bin/dure.mjs" install --global --json </dev/null 2>&1 9>&-',
    ],
  },
  {
    // Only the last answer is printed, so the step reads as one activation.
    // A run the client allowed to downgrade lets it replace a newer release.
    name: "activate",
    rollsBack: true,
    commands: [
      "tries=0",
      `while :; do tries=$((tries + 1)); status=0; answer=$("\${SHELL:-/bin/sh}" -lc "${ACTIVATE_COMMAND} --json\${3:+ --allow-downgrade}" </dev/null 2>&1 9>&-) || status=$?; if [ "$status" -ne 0 ] && [ "$tries" -lt ${ACTIVATE_TRIES} ]; then case "$answer" in *recovering*) sleep ${ACTIVATE_REST_SECONDS} 9>&-; continue;; esac; fi; break; done`,
      'printf %s "$answer"',
      "echo",
      '[ "$status" -eq 0 ]',
    ],
  },
  {
    name: "running",
    rollsBack: true,
    commands: ['cat "$HOME/.dure/backend/control-plane.json" 9>&-'],
  },
]);

const INSTALL_STEPS = Object.freeze([
  LOCK_STEP,
  { name: "extract", rollsBack: false, commands: ['tar -xzf - -C "$staging" "$2" 2>&1 9>&-'] },
  ...UNPACKED_STEPS,
]);

/**
 * The same install of a package the host downloads itself (#3290), from the
 * address `$4` into the staging folder, which only its user can read. It
 * relies on `curl`, and on `sha256sum`, `b2sum` and `od` beside the coreutils
 * every step uses. The client decides: the `download` step reports the size
 * and digests of that one file, `approve` waits for the client's answer on
 * stdin (the run's token), and `extract` unpacks the same file. Without that
 * answer, as when the client refuses the file or is gone, the script ends and
 * the staging folder goes.
 *
 * It keeps one byte more than the release recorded (`$5`) at most, which is
 * enough to tell a larger file. curl follows redirects to HTTPS only, reads
 * no .curlrc, and gives up on an address that doesn't answer, a transfer that
 * stalls, and one that takes longer than its limit. The package is removed
 * once unpacked, so the install needs the room `installSpace` counts.
 *
 * Only a package this host can't get ends with HOST_CANNOT_DOWNLOAD_EXIT. One it
 * can't keep or can't digest fails the step: a copy sent from the client would
 * need the same room and the same host.
 *
 * The client says nothing but empty lines until it is asked
 * (`keepAnswersComing`), so while curl runs a second process reads its end of
 * stdin: it gets past them only when the client is gone, and ends curl, and
 * with it the step. It is ended before the step reports, so the
 * answer is left for `approve`. Both are ended with KILL, which a process that
 * has only just started can't miss. The step runs in a subshell without the
 * lock's descriptor, so the lock is the script's own and goes with it.
 */
const DOWNLOAD_STEPS = Object.freeze([
  LOCK_STEP,
  {
    name: "download",
    rollsBack: false,
    commands: [
      'package="$staging/package"',
      "(exec 9>&- 3<&0",
      `cannot() { echo "$1"; exit ${HOST_CANNOT_DOWNLOAD_EXIT}; }`,
      'failed() { echo "$1"; exit 1; }',
      'for program in curl sha256sum b2sum od head; do command -v "$program" >/dev/null || cannot "it has no $program"; done',
      `{ curl -q --silent --show-error --fail --location --max-redirs 5 --proto "=https" --proto-redir "=https" --connect-timeout 15 --speed-limit 10000 --speed-time 30 --max-time ${HOST_DOWNLOAD_SECONDS} --url "$4" </dev/null 2>"$staging/said" 3<&- & curl=$!`,
      '{ while read -r gone; do :; done; kill -9 "$curl"; } <&3 >/dev/null & watch=$!',
      "ended=0",
      'wait "$curl" || ended=$?',
      'kill -9 "$watch" || :',
      'wait "$watch" || :',
      'echo "$ended" >"$staging/ended"; } 2>/dev/null | head -c "$(($5 + 1))" 2>&1 >"$package" || failed "it could not keep the package"',
      'size=$(($(wc -c <"$package")))',
      'ended=$(cat "$staging/ended")',
      '[ -n "$ended" ] || failed "it could not keep the package"',
      'if [ "$ended" != 0 ] && [ "$size" -le "$5" ]; then said=$(head -n 1 "$staging/said"); cannot "${said:-curl exited with $ended}"; fi',
      'sha256=$(sha256sum <"$package") || failed "its sha256sum failed"',
      'blake2b512=$(b2sum <"$package") || failed "its b2sum failed"',
      'echo "size=$size"',
      'echo "sha256=${sha256%% *}"',
      'echo "blake2b512=${blake2b512%% *}"',
      'echo "head=$(head -c 2 "$package" | od -An -tx1 | tr -dc 0-9a-f)"',
      'echo "trailer=$(tail -c 4 "$package" | od -An -tx1 | tr -dc 0-9a-f)")',
    ],
  },
  {
    name: "approve",
    rollsBack: false,
    commands: ['while read -r answer && [ -z "$answer" ]; do :; done', '[ "$answer" = "$1" ]'],
  },
  {
    name: "extract",
    rollsBack: false,
    commands: ['tar -xzf "$package" -C "$staging" "$2" 2>&1 9>&-', 'rm -f "$package" 9>&-'],
  },
  ...UNPACKED_STEPS,
]);

/**
 * One line for `/bin/sh -c '…'`, which the host's login shell passes on
 * unchanged: no single quote, backslash or newline. The staging directory
 * lives under the home, not a possibly noexec /tmp. `$1` is the run's token,
 * `$2` the payload's tar entry; `$3`, when not empty, allows the activation to
 * downgrade; `$4` and `$5` are the address and size of a package the host
 * downloads.
 * What the script starts keeps no copy of the lock's descriptor.
 */
const installScript = (steps) => [
  "set -eu",
  "umask 022",
  'mkdir -p "$HOME/.cache"',
  `staging=$(mktemp -d "${INSTALL_CACHE}.XXXXXX")`,
  'cleanup() { rm -rf "$staging" 9>&-; }',
  "trap cleanup EXIT",
  // PIPE: the client is gone, which a script that prints learns no other way.
  'trap "exit 129" HUP INT TERM PIPE',
  ...steps.flatMap((step) => [`echo "${STEP_MARKER}${step.name}"`, ...step.commands]),
].join("; ");

export const HOST_INSTALL_SCRIPT = installScript(INSTALL_STEPS);
const HOST_DOWNLOAD_SCRIPT = installScript(DOWNLOAD_STEPS);

/** The install for one run, by the token the client makes for it, of the
 * payload at tar entry `root` of what it sends. One the client allowed to
 * downgrade activates even over a newer release. */
export function hostInstallCommand(token, { root, allowDowngrade = false }) {
  requireInstallArguments(token, root);
  return `/bin/sh -c '${HOST_INSTALL_SCRIPT}' dure-backend-install ${token} ${root}${allowDowngrade ? " allow-downgrade" : ""}`;
}

function requireInstallArguments(token, root) {
  if (!RUN_TOKEN.test(token ?? "")) throw new Error("backend_install_run_invalid");
  if (!PAYLOAD_ENTRY.test(root ?? "")) throw new Error("backend_install_root_invalid");
}

/** The same install of a package of `size` bytes that the host downloads from
 * `url` and unpacks once it reads `token` on stdin (`DOWNLOAD_STEPS`). */
export function hostDownloadCommand(token, { root, allowDowngrade = false, url, size }) {
  requireInstallArguments(token, root);
  if (!PACKAGE_ADDRESS.test(url ?? "")) {
    throw new TypeError("hostDownloadCommand takes only a plain HTTPS address");
  }
  if (!Number.isSafeInteger(size) || size < 1) throw new Error("backend_install_size_invalid");
  return `/bin/sh -c '${HOST_DOWNLOAD_SCRIPT}' dure-backend-install ${token} ${root} '${allowDowngrade ? "allow-downgrade" : ""}' '${url}' '${size}'`;
}

/** What the host says of the package it downloaded, once it waits for the
 * answer; null until then. The bytes `head` and `trailer` are its first two
 * and last four. */
export function hostDownloadReport(stdout) {
  if (!stdout.includes(`${STEP_MARKER}approve\n`)) return null;
  const { size, sha256, blake2b512, head, trailer } = parseHostFacts(
    (hostSteps(stdout).steps.get("download") ?? []).join("\n"),
  );
  return {
    size: Number(size),
    sha256,
    blake2b512,
    head: Buffer.from(head ?? "", "hex"),
    trailer: Buffer.from(trailer ?? "", "hex"),
  };
}

/** Why the host can't download the package itself, or null when its script
 * ended for any other reason. */
export function hostCannotDownload(exchange) {
  if (exchange?.kind !== "nonzero" || exchange.code !== HOST_CANNOT_DOWNLOAD_EXIT) return null;
  const { steps, last } = hostSteps(exchange.stdout);
  return last === "download"
    ? hostText((steps.get(last) ?? []).join("\n"), { maxChars: MAX_QUOTED_CHARS })
    : null;
}

/** Puts back every replaced path as the `backup` of run `token` kept it and
 * prints `restored`; prints `superseded` and changes nothing when another run
 * has backed up since. It prints `kept` and keeps the new commands when the
 * backend there is the new one already: that one takes over by itself once an
 * older one ended, and only its own commands can show and end that. */
export function hostRollbackScript(token) {
  return `# dure-backend-install rollback
${lockedFor(token, 60)}
rollback="${ROLLBACK}"
[ -f "$rollback/paths" ] || exit 0
[ "$(cat "$rollback/run" 2>/dev/null)" = "$run" ] || { echo superseded; exit 0; }
installed=$(cd -P "${INSTALL_ROOT}/current" 2>/dev/null && pwd)
if [ -n "$installed" ] && grep -qF "\\"executablePath\\":\\"$installed/bin/dure-control-plane\\"" "$HOME/.dure/backend/control-plane.json" 2>/dev/null; then
  rm -rf "$rollback"; echo kept; exit 0
fi
i=0
while IFS= read -r path; do
  i=$((i + 1))
  rm -f "$path"
  if [ -e "$rollback/$i" ] || [ -L "$rollback/$i" ]; then cp -P "$rollback/$i" "$path" || exit 1; fi
done < "$rollback/paths"
rm -rf "$rollback"
echo restored
`;
}

/** Asks the host to let this user linger and prints `Linger=` as logind then
 * has it, after what loginctl said. */
export const HOST_LINGERING_SCRIPT = `# dure-backend-install lingering
${DEFINE_ENABLE_LINGERING}enable_lingering 2>&1
${LINGERING_STATE} 2>&1
exit 0
`;

/** Whether the host lets this user linger now, as HOST_LINGERING_SCRIPT found
 * it, and what it said when it does not. */
export function hostLingering(stdout) {
  const { facts, said } = factsAndSaid(stdout.toString("utf8").split("\n"));
  return facts.Linger === "yes" ? { lingers: true, said: null } : { lingers: false, said };
}

/** After run `token`'s profile is pinned: its backup goes, then the start at
 * boot, the releases nothing uses any more, the new Claude chat runtime where an
 * earlier one is, which the freed room helps, then what is missing. The release
 * just installed removes the others, by its own rules. */
export function hostReadinessScript(token) {
  return `# dure-backend-install readiness
${lockedFor(token, 600)}
[ "$(cat "${ROLLBACK}/run" 2>/dev/null)" = "$run" ] && rm -rf "${ROLLBACK}"
echo "${STEP_MARKER}boot"
${BOOT_SERVICE_SCRIPT}
echo "${STEP_MARKER}releases"
"$HOME/.local/bin/dure" backend releases prune --yes --json </dev/null 2>&1 9>&-
echo "${STEP_MARKER}prepare"
"$HOME/.local/bin/dure" backend prepare --if-present --json </dev/null 2>&1 9>&-
echo "${STEP_MARKER}check"
"$HOME/.local/bin/dure" doctor --json </dev/null 2>&1 9>&-
exit 0
`;
}

/** What the host printed, split by step, and the step it reached last. */
export function hostSteps(stdout) {
  const steps = new Map();
  let last;
  for (const line of stdout.toString("utf8").split("\n")) {
    if (line.startsWith(STEP_MARKER)) {
      last = hostText(line.slice(STEP_MARKER.length));
      steps.set(last, []);
    } else if (last !== undefined) {
      steps.get(last).push(line);
    }
  }
  return { steps, last };
}

/** Whether a failure in `step` may have changed the global commands. */
export function stepRollsBack(step) {
  return INSTALL_STEPS.some((candidate) => candidate.name === step && candidate.rollsBack);
}

/** The refusal a failure in `step` with exit `code` means, or undefined for a
 * plain failure. */
export function stepRefusal(step, code) {
  const refusal = INSTALL_STEPS.find((candidate) => candidate.name === step)?.refusal;
  return refusal?.exit === code ? refusal.code : undefined;
}

/** What a step printed, for a person reading a failure. */
export function stepOutput(steps, step) {
  return hostText((steps.get(step) ?? []).join("\n"), { lines: true });
}

/** The JSON document a step printed, around any warning lines. */
function stepDocument(steps, step) {
  const text = (steps.get(step) ?? []).join("\n");
  const start = text.indexOf("{");
  const end = text.lastIndexOf("}");
  if (start < 0 || end < start) return null;
  try {
    return JSON.parse(text.slice(start, end + 1));
  } catch {
    return null;
  }
}

/**
 * The build the install step put in place and whether the backend now running
 * is that build, as the activation reported it. `activate` can join a running
 * backend of a newer control-plane build instead of starting this one.
 */
export function installedBuild(steps) {
  const installed = stepDocument(steps, "install");
  const activated = stepDocument(steps, "activate");
  const running = stepDocument(steps, "running");
  if (typeof installed?.buildId !== "string" || typeof installed.installRoot !== "string") {
    return null;
  }
  const expected = `${installed.installRoot}/versions/${installed.buildId}/bin/dure-control-plane`;
  const executable = running?.controlPlaneIdentity?.executablePath;
  return {
    buildId: hostText(installed.buildId),
    runningExecutable: hostText(executable),
    current:
      activated?.status === "ready" &&
      executable === expected &&
      typeof running.generation === "string" &&
      running.generation === activated.authority?.generation,
  };
}

/**
 * The command that shows the older backend an activation waited for, when that
 * is why it failed: the installed build's own, by its full path. That build
 * stays on the host, and the `dure` that is put back may not know the command.
 * Null for any other failure.
 */
export function olderBackendCommand(steps) {
  const installed = stepDocument(steps, "install");
  if (
    stepDocument(steps, "activate")?.error?.code !== "recovering" ||
    typeof installed?.buildId !== "string" ||
    typeof installed.installRoot !== "string"
  ) {
    return null;
  }
  const dure = hostText(`${installed.installRoot}/versions/${installed.buildId}/bin/dure`, { maxChars: MAX_PATH_CHARS });
  return `${quoteArgument(dure)} backend previous`;
}

/** The state of the older backend that `olderBackendCommand` printed with
 * `--json`, or null when it doesn't stand in the way. One that answers doesn't:
 * the next update stops it the usual way. */
export function olderBackendState(stdout) {
  try {
    const { state } = JSON.parse(stdout.toString("utf8"));
    return ["hung", "unreachable", "unverified"].includes(state) ? state : null;
  } catch {
    return null;
  }
}

/** Whether the host starts its backend when it boots, as the `boot` step found it. */
function hostBootService(steps) {
  const { facts, said } = factsAndSaid(steps.get("boot") ?? []);
  return bootServiceDependency(facts, said);
}

const list = (value) => (Array.isArray(value) ? value : []);
const records = (value) => list(value).filter((entry) => entry !== null && typeof entry === "object");
const texts = (value) => list(value).map((entry) => hostText(String(entry)));

const outOfPlace = ({ id, path, reason }) => ({
  id: hostText(id),
  path: hostText(path),
  reason: hostText(reason),
});

/** What the host's cleanup of unused releases did, as its `releases` step
 * reported it, with what it said as `incomplete` when it ended without a
 * report; null when it never ran. */
export function hostReleaseCleanup(steps) {
  const document = stepDocument(steps, "releases");
  if (document?.kind !== "dure.releases.cleanup") {
    const said = hostText(document?.error?.message) ?? stepOutput(steps, "releases");
    return said ? { ...NO_CLEANUP, incomplete: said } : null;
  }
  return {
    ...NO_CLEANUP,
    integrations: records(document.integrations).map(({ provider, state, reason, command }) => ({
      provider: hostText(provider),
      state: hostText(state),
      reason: hostText(reason),
      command: hostText(command),
    })),
    removed: records(document.removed).map(({ id, version, bytes }) => ({
      id: hostText(id),
      version: hostText(version),
      bytes: Number.isSafeInteger(bytes) ? bytes : null,
    })),
    kept: records(document.kept).map(({ id, version, uses }) => ({
      id: hostText(id),
      version: hostText(version),
      uses: records(uses).map(({ use, by }) => ({
        use: hostText(use),
        by: texts(by),
      })),
    })),
    changed: texts(document.changed),
    unrecognized: texts(document.unrecognized),
    misplaced: records(document.misplaced).map(outOfPlace),
    unfinished: records(document.unfinished).map(outOfPlace),
    unknown: hostText(document.unknown),
  };
}

const NO_CLEANUP = Object.freeze({
  integrations: [],
  removed: [],
  kept: [],
  changed: [],
  unrecognized: [],
  misplaced: [],
  unfinished: [],
  unknown: null,
  incomplete: null,
});

// Keep the doctor's per-provider finding, without copying paths or commands
// from its details. The host may run an older doctor with no details.
function readinessAdvice(dependency) {
  if (dependency.id === "orchestration-integration") {
    const details = records(dependency.details);
    const findings = INSTALLABLE_PROVIDERS.flatMap((id) => {
      const status = details.find(({ provider }) => provider === id)?.status;
      if (!["missing", "outdated", "invalid"].includes(status)) return [];
      const action = status === "missing" ? "install" : "status";
      return [{ id, status, command: integrationCommand(action, id) }];
    });
    if (findings.some(({ status }) => status === "missing")) {
      return {
        fixCommand: findings.length === 1 ? findings[0].command : null,
        guidance: "To reach a running terminal agent, dure send --backend needs its inbox. " +
          "Before starting one, a person can approve a missing integration globally for the provider in use. " +
          findings.map(({ id, status, command }) => `${id} (${status}): ${command}`).join(". "),
      };
    }
  }
  return { fixCommand: hostText(dependency.fixCommand), guidance: hostText(dependency.guidance) };
}

/** Every dependency the host still misses, from `dure doctor` with the fresher
 * entry `dure backend prepare` reported in place of doctor's, and the start at
 * boot. A chat runtime that the first Claude chat can download isn't missing. */
export function hostReadiness(steps) {
  const entries = new Map();
  for (const step of ["check", "prepare"]) {
    const dependencies = stepDocument(steps, step)?.dependencies;
    for (const dependency of Array.isArray(dependencies) ? dependencies : []) {
      if (typeof dependency?.id === "string") entries.set(dependency.id, dependency);
    }
  }
  if (entries.size === 0) return null;
  return [...entries.values(), hostBootService(steps)]
    .filter((dependency) => dependency.ok !== true)
    .map((dependency) => ({
      id: hostText(dependency.id),
      label: hostText(dependency.label) ?? hostText(dependency.id),
      state: hostText(dependency.state),
      ...readinessAdvice(dependency),
    }));
}
