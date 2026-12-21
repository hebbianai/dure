// Pure decision logic for pushing a prebuilt Hmux onto a server that may never
// have had one. Everything here is a function of strings, so the interesting
// cases — an unknown architecture, a build id already filed under different
// bytes, a host that is already correct — are testable without an ssh
// connection. The IO lives in scripts/provision-hmux-remote.mjs.

// Only the artifacts something actually publishes. The Linux entries are the
// statically linked musl trees scripts/stage-hmux-remote-resources.sh stages
// for every app build; they are chosen over a glibc build precisely so the
// server's distribution and libc version stop mattering. The Darwin entries are
// here because a Mac can be a session box too: an Apple silicon build stages its
// own tree (scripts/stage-macos-remote-tools.mjs), and an Intel Mac tree exists
// only when a caller packages it with scripts/package-hmux-prebuilt.sh.
//
// Deliberately a table with no default. A guessed triple that installs and then
// fails to exec is the worst possible failure for this path: it happens after
// `current` has moved, on a machine nobody is watching, and the symptom is a
// phone that cannot attach rather than an install that said no.
export const PREBUILT_TRIPLE_BY_PLATFORM = {
  "Linux x86_64": "x86_64-unknown-linux-musl",
  "Linux amd64": "x86_64-unknown-linux-musl",
  "Linux aarch64": "aarch64-unknown-linux-musl",
  "Linux arm64": "aarch64-unknown-linux-musl",
  "Darwin arm64": "aarch64-apple-darwin",
  "Darwin x86_64": "x86_64-apple-darwin",
};

export class HostRefusal extends Error {
  constructor(reason, message) {
    super(message);
    this.name = "HostRefusal";
    this.reason = reason;
  }
}

export function selectPrebuiltTriple({ system, machine }) {
  if (!system || !machine) {
    throw new HostRefusal(
      "undetected-platform",
      "the remote did not report both `uname -s` and `uname -m`",
    );
  }
  const triple = PREBUILT_TRIPLE_BY_PLATFORM[`${system} ${machine}`];
  if (!triple) {
    throw new HostRefusal(
      "unsupported-platform",
      `no Hmux artifact is published for ${system} ${machine}`,
    );
  }
  return triple;
}

// Quoting for values that are interpolated into a command line the remote shell
// will parse. Every value that crosses this boundary — build ids, staging paths
// — goes through it, including the ones another script already constrained to a
// safe character set: the constraint lives in a different file and can be
// relaxed there without anyone remembering that this file depended on it.
export function quoteForRemoteShell(value) {
  return `'${String(value).replaceAll("'", `'\\''`)}'`;
}

// One round trip that answers everything needed to choose an artifact and to
// tell an install apart from a no-op. `readlink` rather than `realpath`: the
// installed `current` is a relative link (`versions/<build id>`), which is what
// makes a version store relocatable, and realpath would erase that.
export function buildProbeScript() {
  return [
    "set -eu",
    'printf "probe=1\\n"',
    'printf "system=%s\\n" "$(uname -s)"',
    'printf "machine=%s\\n" "$(uname -m)"',
    'hmux_root="$HOME/.local/share/hmux"',
    'if [ -L "$hmux_root/current" ]; then',
    '  hmux_current=$(readlink "$hmux_root/current")',
    '  printf "current=%s\\n" "$hmux_current"',
    '  hmux_current_build=${hmux_current#versions/}',
    '  case "$hmux_current_build" in',
    '    ""|*/*) ;;',
    "    *)",
    '      if [ "$hmux_current" = "versions/$hmux_current_build" ] && [ ! -L "$hmux_root/versions/$hmux_current_build" ] && [ -f "$hmux_root/versions/$hmux_current_build/install.json" ]; then',
    '        hmux_current_release=$(sed -n \'s/^  "packageVersion": "\\(.*\\)",$/\\1/p\' "$hmux_root/versions/$hmux_current_build/install.json" | head -n 1)',
    '        if [ -n "$hmux_current_release" ]; then printf "current_release=%s\\n" "$hmux_current_release"; fi',
    "      fi",
    "      ;;",
    "  esac",
    "fi",
    'if [ -d "$hmux_root/versions" ]; then',
    '  for hmux_entry in "$hmux_root/versions"/*; do',
    '    [ -d "$hmux_entry" ] || continue',
    '    printf "version=%s\\n" "${hmux_entry##*/}"',
    "  done",
    "fi",
  ].join("\n");
}

function parseRelease(version) {
  if (typeof version !== "string") return null;
  const match = /^([0-9]+)\.([0-9]+)\.([0-9]+)(?:[-+].*)?$/.exec(version);
  if (!match) return null;
  return [Number(match[1]), Number(match[2]), Number(match[3])];
}

// Mirrors `hmux_newer_release` in `scripts/install-hmux.sh`: compares the
// leading MAJOR.MINOR.PATCH release and treats prerelease/build suffixes as
// the same release.
export function isNewerRelease(newer, older) {
  const newerParts = parseRelease(newer);
  const olderParts = parseRelease(older);
  if (!newerParts || !olderParts) return false;
  for (let index = 0; index < 3; index += 1) {
    if (newerParts[index] !== olderParts[index]) {
      return newerParts[index] > olderParts[index];
    }
  }
  return false;
}

export function parseProbeOutput(text) {
  const fields = new Map();
  const versions = [];
  for (const line of String(text).split("\n")) {
    const separator = line.indexOf("=");
    if (separator < 0) {
      continue;
    }
    const key = line.slice(0, separator);
    const value = line.slice(separator + 1).trim();
    if (key === "version") {
      versions.push(value);
      continue;
    }
    fields.set(key, value);
  }
  // An ssh session that prints a banner, or a shell that dies before the probe
  // runs, still exits 0 often enough that a missing marker has to be the
  // failure rather than an empty `system`.
  if (fields.get("probe") !== "1") {
    throw new HostRefusal(
      "unreadable-probe",
      "the remote did not return a readable Hmux probe",
    );
  }
  const currentRelease = fields.get("current_release");
  return {
    system: fields.get("system") ?? "",
    machine: fields.get("machine") ?? "",
    current: fields.get("current") ?? null,
    ...(currentRelease ? { currentRelease } : {}),
    versions,
  };
}

// `installedDigest` is the digest of the remote `versions/<buildId>` tree, or
// null when that directory does not exist. It is deliberately a separate input
// rather than something this function fetches, so that the refusal cases are
// reachable in a test without a remote.
export function planHostAction({
  buildId,
  expectedDigest,
  installedDigest,
  packageVersion,
  probe,
}) {
  if (!probe.versions.includes(buildId)) {
    return { action: "install" };
  }
  if (!installedDigest) {
    // The version directory exists but would not hash. Fail closed: the only
    // other move is to push over it, and pushing over an unreadable immutable
    // build is exactly the thing the store exists to prevent.
    return {
      action: "refuse",
      reason: "unreadable-installed-build",
      message:
        `${buildId} is already filed on this host but its tree could not be ` +
        "hashed; inspect ~/.local/share/hmux/versions/" +
        `${buildId} by hand before provisioning again`,
    };
  }
  if (installedDigest !== expectedDigest) {
    // The immutable store would refuse this on its own, with a one-line
    // "refusing to replace immutable Hmux build". Catching it here instead
    // means the operator is told *why* the two disagree and what to do, and
    // means no bytes are uploaded to a host that was never going to accept
    // them.
    return {
      action: "refuse",
      reason: "build-id-conflict",
      message:
        `${buildId} is already installed on this host with different bytes ` +
        `(host ${installedDigest}, artifact ${expectedDigest}); nothing was ` +
        "changed. Publish the new build under its own build id, or remove " +
        `~/.local/share/hmux/versions/${buildId} after confirming no Host is ` +
        "running from it",
    };
  }
  if (probe.current === `versions/${buildId}`) {
    return { action: "none" };
  }
  if (isNewerRelease(probe.currentRelease, packageVersion)) {
    return { action: "keep-newer" };
  }
  // Right bytes, wrong `current`: a previous run was interrupted between the
  // copy and the symlink swap, or an operator rolled back. Re-running the
  // installer is the correct repair, and it is not a no-op, so it does not get
  // to claim it was one.
  return { action: "activate" };
}

// What an installer run did, read from `current` afterwards. The installer
// never moves `current` to an older release, so a host whose `current` names
// another build kept a newer one there and only gained this build beside it.
export function settledHostOutcome(action, buildId, probeAfter) {
  if (probeAfter.current !== `versions/${buildId}`) {
    return "kept-newer";
  }
  return action === "activate" ? "activated" : "installed";
}

export function summarizeResults(results) {
  const failed = results.filter((result) => result.outcome === "failed");
  const changed = results.filter(
    (result) => result.outcome === "installed" || result.outcome === "activated",
  );
  // A host that kept a newer `current` still runs what it ran before.
  const unchanged = results.filter(
    (result) =>
      result.outcome === "already-current" || result.outcome === "kept-newer",
  );
  return {
    changed: changed.map((result) => result.host),
    failed: failed.map((result) => result.host),
    total: results.length,
    unchanged: unchanged.map((result) => result.host),
  };
}
