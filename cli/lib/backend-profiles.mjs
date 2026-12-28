import { absoluteProgramPath, environmentValue } from "./program-launch.mjs";
import { readVerifiedOwnerBytes } from "./fd-verified-read.mjs";
import { createHash, randomUUID } from "node:crypto";
import { constants as fsConstants } from "node:fs";
import { homedir } from "node:os";
import { basename, dirname, isAbsolute, join } from "node:path";
import { TextDecoder } from "node:util";
import { ownsEntry, requireClosedHome } from "./app-control-location.mjs";
import { MAX_ACCEPTED_BACKEND_CAPABILITIES_V1 } from "./backend-capabilities.mjs";
import { isSshHostWord } from "./ssh-config-address.mjs";
import { isDureBackendProfileIdV1, isDureSshHostIdV1 } from "./contracts/protocol-identity.mjs";
import { boundedText, record } from "./contracts/wire-validation.mjs";
import { shortId } from "./short-id.mjs";
import { formatAppSshHostLabel, printableHostText } from "./ssh-host-selection.mjs";

export const BACKEND_PROFILES_SCHEMA_VERSION = 1;
export const BACKEND_PROFILES_KIND = "dure.backend_profiles";
export const BACKEND_PROFILES_FILE = "backend-profiles.json";

// Both profile publishers use a lowercase v4 UUID. Reconstruct the whole
// name so the reader accepts exactly the writer's spelling.
export function profileFileStaging(folder, stem) {
  const fileName = (uuid) => `.${stem}-${uuid}.tmp`;
  return {
    folder,
    ownsEntry,
    newPath: () => join(folder, fileName(randomUUID())),
    matches(name) {
      const uuid = /[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}/u.exec(name);
      return uuid !== null && name === fileName(uuid[0]);
    },
  };
}

export function profileCatalogStaging(path) {
  if (basename(path) === BACKEND_PROFILES_FILE) return profileFileStaging(dirname(path), "backend-profiles");
}

// Profiles store their backend's capability list, so readers accept a catalog
// sized for MAX_ACCEPTED_BACKEND_CAPABILITIES_V1 while writers stay within the
// size every reader still in use accepts (backend-capabilities.mjs). Every
// reader since v0.2.94 accepts the whole read size.
export const MAX_BACKEND_PROFILES_READ_BYTES = 1024 * 1024;
export const MAX_BACKEND_PROFILES_WRITE_BYTES = MAX_BACKEND_PROFILES_READ_BYTES;
export const MAX_BACKEND_PROFILES = 32;
export const DEFAULT_BACKEND_PROFILE_DEADLINE_MS = 10_000;
export const MAX_BACKEND_PROFILE_DEADLINE_MS = 190_000;

const MAX_ID_LENGTH = 64;
const MAX_SHORT_STRING_LENGTH = 256;
const MAX_PATH_LENGTH = 1_024;
const DEFAULT_SSH_CONNECT_TIMEOUT_MS = 5_000;
const CREDENTIAL_REFERENCE_PREFIX = "credential-profile:";
const KNOWN_HOSTS_REFERENCE_PREFIX = "known-hosts-profile:";
const GENERATION = /^[A-Za-z0-9](?:[A-Za-z0-9._:-]{0,126}[A-Za-z0-9])?$/;
const CAPABILITY = /^[a-z0-9](?:[a-z0-9._-]{0,126}[a-z0-9])?$/;
const SSH_HOST = /^[A-Za-z0-9](?:[A-Za-z0-9.:-]{0,251}[A-Za-z0-9])?$/;
const SSH_USER = /^[A-Za-z_][A-Za-z0-9_-]{0,63}$/;
const GENERATED_APP_HOST_ID = /^host-[A-Za-z0-9_-]+$/;
const SHELL_SAFE_APP_HOST_ID = /^[A-Za-z0-9][A-Za-z0-9._:-]*$/;

const MESSAGES = Object.freeze({
  backend_profiles_auth_invalid: "backend profile authentication is invalid",
  backend_profiles_capabilities_invalid:
    "backend profile capabilities are invalid",
  backend_profiles_config_changed:
    "backend profiles configuration changed while it was read",
  backend_profiles_config_missing: "backend profiles configuration is missing",
  backend_profiles_config_too_large:
    "backend profiles configuration exceeds its byte bound",
  backend_profiles_config_untrusted_platform:
    "the platform cannot provide no-follow backend profile reads",
  backend_profiles_config_unavailable:
    "backend profiles configuration could not be read",
  backend_profiles_config_unsafe:
    "backend profiles configuration is not an owner-only regular file",
  backend_profiles_default_ambiguous:
    "backend profiles configuration declares more than one default",
  backend_profiles_endpoint_invalid: "backend profile endpoint is invalid",
  backend_profiles_expected_invalid:
    "backend profile expected identity is invalid",
  backend_profiles_json_invalid: "backend profiles configuration is not valid JSON",
  backend_profiles_utf8_invalid:
    "backend profiles configuration is not valid UTF-8",
  backend_profiles_profile_count_invalid:
    "backend profiles configuration has an invalid profile count",
  backend_profiles_profile_id_duplicate:
    "backend profiles configuration contains a duplicate profile id",
  backend_profiles_profile_id_invalid: "backend profile id is invalid",
  backend_profiles_profile_invalid: "backend profile is invalid",
  backend_profiles_protocol_invalid: "backend profile protocol range is invalid",
  backend_profiles_schema_invalid: "backend profiles configuration schema is invalid",
  backend_profiles_selection_missing:
    "no backend profile selector or unique default is available",
  backend_profiles_selection_not_found: "selected backend profile does not exist",
  backend_profiles_selector_invalid: "backend profile selector is invalid",
  backend_profiles_transport_invalid: "backend profile transport is invalid",
  backend_profiles_trust_invalid: "backend profile trust policy is invalid",
  backend_profiles_unknown_field: "backend profiles configuration has an unknown field",
  backend_profiles_add_host_key_certified_only:
    "only a certificate authority vouches for that SSH host, and a backend profile " +
    "needs the host's own key",
  backend_profiles_add_host_key_changed:
    "the keys Dure trusts for that SSH host changed while Dure connected to it",
  backend_profiles_add_home_mismatch:
    "a key you stop trusting in the Dure app would not leave a profile kept here",
  backend_profiles_add_host_invalid: "that is not an SSH host ID the Dure app makes",
  backend_profiles_add_host_key_unknown: "no key is trusted for that SSH host",
  backend_profiles_add_key_unavailable:
    "that SSH host's key file is missing or is not an owner-only regular file",
  backend_profiles_add_no_backend:
    "no Dure backend answered on that SSH host; nothing was installed or written",
  backend_profiles_add_password_auth:
    "an SSH host that uses password authentication cannot be a backend profile",
  backend_profiles_add_profile_exists:
    "that backend profile ID already points to a different destination",
  backend_profiles_add_ssh_failed: "could not connect to that SSH host",
  backend_profiles_remove_not_ssh:
    "dure profiles remove removes a backend profile that reaches its host over SSH; " +
    "this computer's own backend keeps its profile",
  backend_profiles_removals_unreadable:
    "Dure can't read its record of removed backend profiles (backend-profile-removals.d), " +
    "so no consent to messages holds and nothing was removed",
  backend_profiles_removals_full:
    "Dure's record of removed backend profiles is full until this computer's backend " +
    "handles it; nothing was removed",
  backend_profiles_removals_unwritable:
    "Dure couldn't record the removal in backend-profile-removals.d; nothing was removed",
  backend_profiles_repin_gone: "Dure isn't installed on that host any more",
  backend_profiles_repin_other_backend:
    "that host now runs another backend than the one this profile pins",
  backend_profiles_repin_other_install:
    "that host now runs another install of Dure than the one this profile pinned",
  backend_profiles_repin_older_release:
    "the backend that host runs now is an older Dure release than the one this profile pinned",
  backend_profiles_repin_unrecorded:
    "this computer has no record of which backend this profile pinned",
  backend_profiles_repin_unchecked:
    "could not read which install and release that host runs now",
  backend_profiles_update_not_ssh:
    "dure backend update and dure backend repin work on a backend that a profile reaches over SSH with its own known_hosts file",
});

export const BACKEND_SETUP_GUIDE =
  "https://docs.dureai.dev/en/cli-and-automation#add-a-remote-backend";

/** An automatic re-pin refused: the person decides. */
const PIN_IF_TRUSTED = "if you trust it, pin it with `dure backend repin` and the same ID";
const REPIN_BY_PERSON = `Nothing was written. ${PIN_IF_TRUSTED[0].toUpperCase()}${PIN_IF_TRUSTED.slice(1)}`;

/** What to do about a refusal. It follows the message and its detail, so the
 * reason is read first and the remedy last. */
const NEXT_STEPS = Object.freeze({
  backend_profiles_add_no_backend:
    "Start one there: on a Linux host, run `dure backend install` from this computer " +
    "with the same ID and --host, which installs this computer's release there and adds " +
    "this profile; on a Mac, open the Dure app, then retry; on another host, build the " +
    "Dure CLI there from the source revision `dure version --json` prints on this " +
    `computer, run \`dure backend activate\`, then retry. Steps: ${BACKEND_SETUP_GUIDE}`,
  backend_profiles_add_host_key_changed:
    "Check the host's key in Dure, then run the same command again with the same ID and --host",
  backend_profiles_add_home_mismatch:
    "Run it with DURE_ORCHESTRATION_HOME unset or set to the app's folder, or start the app " +
    "with DURE_HOME set to this CLI's folder",
  backend_profiles_add_password_auth: "Register it with a key file or an SSH agent",
  backend_profiles_add_ssh_failed: "Check its key, SSH agent and network, then retry",
  backend_profiles_repin_gone:
    "Nothing was written. Set it up again with `dure backend install` with the same ID and --host, " +
    "or take the profile out with `dure profiles remove`",
  backend_profiles_repin_other_backend:
    "If you trust it, add this profile again with `dure profiles add` with the same ID and --host",
  backend_profiles_repin_other_install: REPIN_BY_PERSON,
  backend_profiles_repin_older_release: REPIN_BY_PERSON,
  backend_profiles_repin_unrecorded:
    `${REPIN_BY_PERSON}. A profile that is no Host's backend yet gets a record only from ` +
    "`dure profiles add` with the same ID and --host",
  backend_profiles_repin_unchecked: `Nothing was written. Try again, or ${PIN_IF_TRUSTED}`,
  backend_profiles_removals_unreadable:
    "Run `dure profiles messages --reset`, which drops every consent to messages and relay and " +
    "starts the record again, then remove the profile",
  backend_profiles_removals_full:
    "Run `dure profiles messages <ID>` for any profile so this computer's backend handles it, " +
    "then retry; if it is still full, `dure profiles messages --reset` drops every consent to " +
    "messages and relay and starts it again",
});

export class BackendProfileError extends Error {
  /** `releases`: the two releases an older-release refusal compared, for a
   * client to name. */
  constructor(code, options = {}) {
    const message = MESSAGES[code] ?? "backend profiles operation failed";
    const stated = options.detail === undefined ? message : `${message}: ${options.detail}`;
    const nextStep = options.loginDenied ? undefined : NEXT_STEPS[code];
    super(nextStep === undefined ? stated : `${stated}. ${nextStep}`, options);
    this.code = code;
    this.detail = options.detail;
    this.name = "BackendProfileError";
    if (options.releases !== undefined) this.releases = options.releases;
  }
}

function fail(code, options) {
  throw new BackendProfileError(code, options);
}

function assertRecord(value, code) {
  if (!record(value)) fail(code);
}

function assertOnlyKeys(value, allowed) {
  for (const key of Object.keys(value)) {
    if (!allowed.has(key)) fail("backend_profiles_unknown_field");
  }
}

function validBoundedString(value, maximum = MAX_SHORT_STRING_LENGTH) {
  return boundedText(value, maximum, { unit: "utf16" });
}

export function parseProfileId(value, code = "backend_profiles_profile_id_invalid") {
  if (
    !validBoundedString(value, MAX_ID_LENGTH) ||
    !isDureBackendProfileIdV1(value)
  ) {
    fail(code);
  }
  return value;
}

function parseAbsolutePath(value, code) {
  if (!validBoundedString(value, MAX_PATH_LENGTH) || !isAbsolute(value)) {
    fail(code);
  }
  return value;
}

function parsePort(value, code) {
  if (!Number.isSafeInteger(value) || value < 1 || value > 65_535) fail(code);
  return value;
}

function parsePositiveInteger(value, maximum, code) {
  if (!Number.isSafeInteger(value) || value < 1 || value > maximum) fail(code);
  return value;
}

function parseNamespacedReference(value, prefix, code) {
  if (
    !validBoundedString(value, MAX_SHORT_STRING_LENGTH) ||
    !value.startsWith(prefix)
  ) {
    fail(code);
  }
  const referenceId = value.slice(prefix.length);
  if (`${prefix}${parseProfileId(referenceId, code)}` !== value) fail(code);
  return value;
}

export function localEndpointSupported(endpoint, platform = process.platform) {
  if (platform === "win32") {
    return endpoint?.kind === "windows_named_pipe" && typeof endpoint.name === "string" &&
      /^\\\\\.\\pipe\\dure-[a-f0-9]{32}$/.test(endpoint.name);
  }
  return endpoint?.kind === "unix_socket" && !/^\\\\\.\\pipe\\/i.test(endpoint.path);
}

function parseEndpoint(value) {
  const code = "backend_profiles_endpoint_invalid";
  assertRecord(value, code);
  if (value.kind === "unix_socket") {
    assertOnlyKeys(value, new Set(["kind", "path"]));
    return {
      kind: "unix_socket",
      path: parseAbsolutePath(value.path, code),
    };
  }
  if (value.kind === "windows_named_pipe") {
    assertOnlyKeys(value, new Set(["kind", "name"]));
    if (
      !validBoundedString(value.name, MAX_PATH_LENGTH) ||
      !value.name.startsWith("\\\\.\\pipe\\")
    ) {
      fail(code);
    }
    return { kind: "windows_named_pipe", name: value.name };
  }
  if (value.kind === "tcp") {
    assertOnlyKeys(value, new Set(["kind", "host", "port"]));
    if (!validBoundedString(value.host) || !SSH_HOST.test(value.host)) fail(code);
    return { kind: "tcp", host: value.host, port: parsePort(value.port, code) };
  }
  fail(code);
}

function parseTransport(value, deadlineMs, platform) {
  const code = "backend_profiles_transport_invalid";
  assertRecord(value, code);
  if (value.kind === "local") {
    assertOnlyKeys(value, new Set(["kind", "endpoint"]));
    const endpoint = parseEndpoint(value.endpoint);
    if (endpoint.kind === "tcp") fail(code);
    if (!localEndpointSupported(endpoint, platform)) fail("backend_profiles_endpoint_invalid");
    return { kind: "local", endpoint };
  }
  if (value.kind === "ssh") {
    assertOnlyKeys(
      value,
      new Set([
        "kind",
        "host",
        "port",
        "user",
        "endpoint",
        "batchMode",
        "strictHostKeyChecking",
        "connectTimeoutMs",
      ]),
    );
    if (!validBoundedString(value.host) || !SSH_HOST.test(value.host)) fail(code);
    if (!validBoundedString(value.user, 64) || !SSH_USER.test(value.user)) {
      fail(code);
    }
    const batchMode = value.batchMode ?? true;
    const strictHostKeyChecking = value.strictHostKeyChecking ?? "yes";
    const connectTimeoutMs = parsePositiveInteger(
      value.connectTimeoutMs ??
        Math.min(DEFAULT_SSH_CONNECT_TIMEOUT_MS, deadlineMs),
      deadlineMs,
      code,
    );
    if (batchMode !== true || strictHostKeyChecking !== "yes") fail(code);
    return {
      kind: "ssh",
      host: value.host,
      port: parsePort(value.port, code),
      user: value.user,
      endpoint: parseEndpoint(value.endpoint),
      batchMode: true,
      strictHostKeyChecking: "yes",
      connectTimeoutMs,
    };
  }
  fail(code);
}

function parseAuth(value, transportKind) {
  const code = "backend_profiles_auth_invalid";
  assertRecord(value, code);
  if (transportKind === "local" && value.kind === "peer") {
    assertOnlyKeys(value, new Set(["kind"]));
    return { kind: "peer" };
  }
  if (transportKind === "ssh" && value.kind === "ssh_agent") {
    assertOnlyKeys(value, new Set(["kind"]));
    return { kind: "ssh_agent" };
  }
  if (transportKind === "ssh" && value.kind === "identity_file") {
    assertOnlyKeys(value, new Set(["kind", "reference"]));
    return {
      kind: "identity_file",
      reference: parseNamespacedReference(
        value.reference,
        CREDENTIAL_REFERENCE_PREFIX,
        code,
      ),
    };
  }
  fail(code);
}

function parseTrust(value, transportKind) {
  const code = "backend_profiles_trust_invalid";
  assertRecord(value, code);
  if (transportKind === "local" && value.kind === "local_peer") {
    assertOnlyKeys(value, new Set(["kind"]));
    return { kind: "local_peer" };
  }
  if (transportKind === "ssh" && value.kind === "known_hosts") {
    assertOnlyKeys(value, new Set(["kind", "reference"]));
    return {
      kind: "known_hosts",
      reference: parseNamespacedReference(
        value.reference,
        KNOWN_HOSTS_REFERENCE_PREFIX,
        code,
      ),
    };
  }
  fail(code);
}

function parseVersion(value) {
  const code = "backend_profiles_protocol_invalid";
  assertRecord(value, code);
  assertOnlyKeys(value, new Set(["major", "minor"]));
  if (
    !Number.isSafeInteger(value.major) ||
    value.major < 0 ||
    value.major > 65_535 ||
    !Number.isSafeInteger(value.minor) ||
    value.minor < 0 ||
    value.minor > 65_535
  ) {
    fail(code);
  }
  return { major: value.major, minor: value.minor };
}

function compareVersions(left, right) {
  return left.major === right.major
    ? left.minor - right.minor
    : left.major - right.major;
}

function parseCapabilities(value) {
  const code = "backend_profiles_capabilities_invalid";
  if (!Array.isArray(value) || value.length > MAX_ACCEPTED_BACKEND_CAPABILITIES_V1) fail(code);
  const capabilities = value.map((capability) => {
    if (
      !validBoundedString(capability, 128) ||
      !CAPABILITY.test(capability)
    ) {
      fail(code);
    }
    return capability;
  });
  if (new Set(capabilities).size !== capabilities.length) fail(code);
  return capabilities.sort();
}

function parseExpected(value) {
  const code = "backend_profiles_expected_invalid";
  assertRecord(value, code);
  assertOnlyKeys(
    value,
    new Set(["backendId", "generation", "protocol", "capabilities"]),
  );
  const backendId = parseProfileId(value.backendId, code);
  if (
    !validBoundedString(value.generation, 128) ||
    !GENERATION.test(value.generation)
  ) {
    fail(code);
  }
  assertRecord(value.protocol, "backend_profiles_protocol_invalid");
  assertOnlyKeys(value.protocol, new Set(["minimum", "maximum"]));
  const minimum = parseVersion(value.protocol.minimum);
  const maximum = parseVersion(value.protocol.maximum);
  if (compareVersions(minimum, maximum) > 0) {
    fail("backend_profiles_protocol_invalid");
  }
  return {
    backendId,
    generation: value.generation,
    protocol: { minimum, maximum },
    capabilities: parseCapabilities(value.capabilities),
  };
}

// A folded SSH record replaces all three side catalogs together. An omitted
// alias or Host in it stays absent even while the old files remain on disk.
function parseProfileSsh(ssh, transport, auth) {
  const code = "backend_profiles_profile_invalid";
  assertRecord(ssh, code);
  assertOnlyKeys(ssh, new Set([
    "knownHostsFile", "identityFile", "sshConfigAlias", "hostId",
    "generation", "instanceId", "release", "lastAutomaticRepin",
  ]));
  const path = (value) => boundedText(value, MAX_PATH_LENGTH, { rejectC1: true }) && isAbsolute(value);
  if (
    transport.kind !== "ssh" ||
    !path(ssh.knownHostsFile) ||
    (auth.kind === "identity_file" ? !path(ssh.identityFile) : ssh.identityFile !== undefined) ||
    (ssh.sshConfigAlias !== undefined && !isSshHostWord(ssh.sshConfigAlias)) ||
    (ssh.hostId !== undefined && !isDureSshHostIdV1(ssh.hostId)) ||
    [ssh.generation, ssh.instanceId, ssh.release].some((value) => value !== undefined && typeof value !== "string")
  ) fail(code);
  return Object.freeze(ssh);
}

/** The local inputs to the SSH resolver. Public projections omit these paths. */
export function sshProfileReferences({ auth, id, trust, ssh }) {
  return { auth: { ...auth }, profileId: id, trust: { ...trust }, ...(ssh && { ssh }) };
}

// Keep the catalog's Host index with a selected legacy profile. A symbol
// follows a profile spread but can never become a field of a JSON write.
const FOLDED_HOST_IDS = Symbol("foldedHostIds");

export function profileHostLink(profile, loadLink) {
  if (profile.ssh) return profile.ssh.hostId === undefined ? undefined : profile.ssh;
  const link = loadLink(profile.id);
  return profile[FOLDED_HOST_IDS]?.has(link?.hostId) ? undefined : link;
}

function parseProfile(value, platform) {
  const code = "backend_profiles_profile_invalid";
  assertRecord(value, code);
  assertOnlyKeys(
    value,
    new Set([
      "id",
      "default",
      "transport",
      "auth",
      "trust",
      "expected",
      "deadlineMs",
      "ssh",
    ]),
  );
  if (value.default !== undefined && typeof value.default !== "boolean") {
    fail(code);
  }
  const deadlineMs = parsePositiveInteger(
    value.deadlineMs ?? DEFAULT_BACKEND_PROFILE_DEADLINE_MS,
    MAX_BACKEND_PROFILE_DEADLINE_MS,
    code,
  );
  const transport = parseTransport(value.transport, deadlineMs, platform);
  const auth = parseAuth(value.auth, transport.kind);
  return {
    id: parseProfileId(value.id),
    default: value.default === true,
    transport,
    auth,
    ...(value.ssh === undefined ? {} : { ssh: parseProfileSsh(value.ssh, transport, auth) }),
    trust: parseTrust(value.trust, transport.kind),
    expected: parseExpected(value.expected),
    deadlineMs,
  };
}

export function parseBackendProfiles(source, { platform = process.platform } = {}) {
  let value;
  try {
    value = JSON.parse(source);
  } catch {
    fail("backend_profiles_json_invalid");
  }
  assertRecord(value, "backend_profiles_schema_invalid");
  assertOnlyKeys(value, new Set(["schemaVersion", "kind", "profiles"]));
  if (
    value.schemaVersion !== BACKEND_PROFILES_SCHEMA_VERSION ||
    value.kind !== BACKEND_PROFILES_KIND ||
    !Array.isArray(value.profiles) ||
    value.profiles.length < 1 ||
    value.profiles.length > MAX_BACKEND_PROFILES
  ) {
    fail(
      Array.isArray(value.profiles) &&
        (value.profiles.length < 1 || value.profiles.length > MAX_BACKEND_PROFILES)
        ? "backend_profiles_profile_count_invalid"
        : "backend_profiles_schema_invalid",
    );
  }
  const profiles = value.profiles.map((profile) => parseProfile(profile, platform));
  const ids = new Set();
  const hosts = new Set();
  let defaults = 0;
  for (const profile of profiles) {
    if (ids.has(profile.id)) fail("backend_profiles_profile_id_duplicate");
    ids.add(profile.id);
    if (profile.ssh?.hostId !== undefined) {
      if (hosts.has(profile.ssh.hostId)) fail("backend_profiles_profile_invalid");
      hosts.add(profile.ssh.hostId);
    }
    if (profile.default) defaults += 1;
  }
  if (defaults > 1) fail("backend_profiles_default_ambiguous");
  if (hosts.size) {
    for (const profile of profiles) {
      if (profile.transport.kind === "ssh" && !profile.ssh) profile[FOLDED_HOST_IDS] = hosts;
    }
  }
  profiles.sort((left, right) =>
    left.id < right.id ? -1 : left.id > right.id ? 1 : 0,
  );
  return {
    schemaVersion: BACKEND_PROFILES_SCHEMA_VERSION,
    kind: BACKEND_PROFILES_KIND,
    profiles,
  };
}

export function resolveBackendProfilesPath({
  environment = process.env,
  homeDirectory = homedir(),
  platform = process.platform,
} = {}) {
  const override = environmentValue(environment, "DURE_ORCHESTRATION_HOME", platform) || environmentValue(environment, "DURE_HOME", platform);
  if (override !== undefined && override !== "") {
    if (!validBoundedString(override, MAX_PATH_LENGTH) || !absoluteProgramPath(override, platform)) {
      fail("backend_profiles_config_unsafe");
    }
    return join(override, BACKEND_PROFILES_FILE);
  }
  return join(homeDirectory, ".dure", BACKEND_PROFILES_FILE);
}

/** The Dure home this CLI acts on: where its profile catalog is. */
export function appHome(environment = process.env, platform = process.platform) {
  return dirname(
    resolveBackendProfilesPath({
      environment, platform,
      homeDirectory: platform === "win32" ? homedir() : environment.HOME || homedir(),
    }),
  );
}

export function requireBackendProfileNoFollowFlag(
  flag = fsConstants.O_NOFOLLOW,
  platform = process.platform,
) {
  if (platform === "win32") return 0;
  if (!Number.isSafeInteger(flag) || flag <= 0) {
    fail("backend_profiles_config_untrusted_platform");
  }
  return flag;
}

function readOwnerOnlyFile(filePath, platform) {
  try {
    const buffer = readVerifiedOwnerBytes(filePath, MAX_BACKEND_PROFILES_READ_BYTES, {
      platform,
      staging: platform === "win32" ? profileCatalogStaging(filePath) : undefined,
      noFollow: () => requireBackendProfileNoFollowFlag(undefined, platform),
      refuse: (reason) => fail("backend_profiles_config_" + reason),
    });
    try {
      return new TextDecoder("utf-8", { fatal: true }).decode(buffer);
    } catch {
      fail("backend_profiles_utf8_invalid");
    }
  } catch (error) {
    if (error instanceof BackendProfileError) throw error;
    if (error?.code === "ENOENT") fail("backend_profiles_config_missing");
    if (["ELOOP", "EISDIR", "EPERM", "EACCES"].includes(error?.code)) {
      fail("backend_profiles_config_unsafe");
    }
    fail("backend_profiles_config_unavailable", { cause: error });
  }
}

export function loadBackendProfiles(options = {}) {
  // Every request goes where the catalog says, also those of a process that
  // began before its folder was there (`dure tui`).
  requireClosedHome(options.environment);
  const platform = options.platform ?? process.platform;
  const configPath = options.configPath ?? resolveBackendProfilesPath(options);
  return parseBackendProfiles(readOwnerOnlyFile(configPath, platform), { platform });
}

/** The exact command that makes an app SSH host usable as `--backend`. The
 * suggested ID equals the host ID when that is already a valid profile ID, so
 * the `--backend` the user just tried works once the command has run. */
export function backendProfileAddCommand(hostId) {
  if (
    !validBoundedString(hostId, MAX_SHORT_STRING_LENGTH) ||
    !SHELL_SAFE_APP_HOST_ID.test(hostId)
  ) {
    return undefined;
  }
  const profileId = hostId
    .toLowerCase()
    .replace(/[^a-z0-9._-]/gu, "-")
    .slice(0, MAX_ID_LENGTH)
    .replace(/^[^a-z0-9]+|[^a-z0-9]+$/gu, "");
  return isDureBackendProfileIdV1(profileId)
    ? `dure profiles add ${profileId} --host ${hostId}`
    : undefined;
}

/** Whether an SSH profile's transport connects to this destination: the
 * host, port and user that `dure profiles add --host` copies from an app SSH
 * host into the profile. */
export function reachesSshDestination(transport, { host, port, user }) {
  return (
    transport?.kind === "ssh" &&
    transport.host === host &&
    transport.port === port &&
    transport.user === user
  );
}

/** The profiles that reach an app SSH host, as `dure profiles add` and
 * `dure backend install` pin it: the one pinned for that Host when `links`
 * (`readBackendHostLinks`) records one, otherwise those pinned before Hosts
 * were recorded, never one pinned for another Host at the same address. Like
 * the app's route owner, a caller treats the host as served only when
 * exactly one does: an older profile for the same host can name a backend
 * generation that has since been replaced. */
export function backendProfilesForSshHost(catalog, host, links = new Map()) {
  const reaching = catalog.profiles.filter((profile) =>
    reachesSshDestination(profile.transport, host),
  );
  const link = (profile) => profileHostLink(profile, (id) => links.get(id));
  const pinned = reaching.filter((profile) => link(profile)?.hostId === host.id);
  return pinned.length > 0 ? pinned : reaching.filter((profile) => !link(profile));
}

/** The registered app SSH host that `profile` reaches, using the same link and
 * destination rules as `backendProfilesForSshHost` (honoring folded
 * `profile.ssh`, `FOLDED_HOST_IDS` invalidation, and unique unlinked fallback). */
export function sshHostForBackendProfile(catalog, profile, sshHosts, links = new Map()) {
  if (profile?.transport?.kind !== "ssh" || !Array.isArray(sshHosts) || sshHosts.length === 0) {
    return undefined;
  }
  const link = (candidate) => profileHostLink(candidate, (id) => links.get(id));
  const ownLink = link(profile);
  if (ownLink?.hostId) {
    const linked = sshHosts.find((host) => host.id === ownLink.hostId);
    return linked && reachesSshDestination(profile.transport, linked) ? linked : undefined;
  }
  const linkedToOther = new Set();
  for (const other of catalog?.profiles ?? []) {
    if (other.id === profile.id) continue;
    const otherLink = link(other);
    if (otherLink?.hostId) linkedToOther.add(otherLink.hostId);
  }
  const matching = sshHosts.filter(
    (host) => !linkedToOther.has(host.id) && reachesSshDestination(profile.transport, host),
  );
  return matching.length === 1 ? matching[0] : undefined;
}

function failUnknownSelector(code, selector) {
  const nextCommand =
    typeof selector === "string" && GENERATED_APP_HOST_ID.test(selector)
      ? backendProfileAddCommand(selector)
      : undefined;
  fail(
    code,
    nextCommand === undefined
      ? undefined
      : {
          detail: `${selector} is an app SSH host, not a backend profile. Create its profile with: ${nextCommand}`,
        },
  );
}

function parseSelector(value) {
  if (typeof value === "string" && !isDureBackendProfileIdV1(value)) {
    failUnknownSelector("backend_profiles_selector_invalid", value);
  }
  return parseProfileId(value, "backend_profiles_selector_invalid");
}

export function selectBackendProfile(
  catalog,
  { explicitId, environment = process.env } = {},
) {
  const environmentId = environmentValue(environment, "DURE_ORCHESTRATION_HOME")
    ? "local"
    : environmentValue(environment, "DURE_BACKEND_PROFILE");
  let selectedId;
  let source;
  if (explicitId !== undefined) {
    selectedId = parseSelector(explicitId);
    source = "cli";
  } else if (environmentId !== undefined && environmentId !== "") {
    selectedId = parseSelector(environmentId);
    source = "environment";
  } else {
    const defaults = catalog.profiles.filter((profile) => profile.default);
    if (defaults.length !== 1) fail("backend_profiles_selection_missing");
    selectedId = defaults[0].id;
    source = "default";
  }
  const profile = catalog.profiles.find((item) => item.id === selectedId);
  if (!profile) failUnknownSelector("backend_profiles_selection_not_found", selectedId);
  return { profile, source };
}

function endpointId(endpoint) {
  const authority =
    endpoint.kind === "unix_socket"
      ? endpoint.path
      : endpoint.kind === "windows_named_pipe"
        ? endpoint.name
        : `${endpoint.host}:${endpoint.port}`;
  return `e_${createHash("sha256").update(`${endpoint.kind}\0${authority}`).digest("hex").slice(0, 16)}`;
}

function projectEndpoint(endpoint) {
  return { kind: endpoint.kind, id: endpointId(endpoint) };
}

export function projectBackendProfile(profile) {
  const transport =
    profile.transport.kind === "local"
      ? {
          kind: "local",
          endpoint: projectEndpoint(profile.transport.endpoint),
        }
      : {
          kind: "ssh",
          host: profile.transport.host,
          port: profile.transport.port,
          user: profile.transport.user,
          endpoint: projectEndpoint(profile.transport.endpoint),
          batchMode: profile.transport.batchMode,
          strictHostKeyChecking: profile.transport.strictHostKeyChecking,
          connectTimeoutMs: profile.transport.connectTimeoutMs,
        };
  const auth =
    profile.auth.kind === "identity_file"
      ? { kind: "identity_file", referenceKind: "private_key_file" }
      : { kind: profile.auth.kind, referenceKind: null };
  const trust =
    profile.trust.kind === "known_hosts"
      ? { kind: "known_hosts", referenceKind: "known_hosts_file" }
      : { kind: profile.trust.kind, referenceKind: null };
  return {
    id: profile.id,
    default: profile.default,
    transport,
    auth,
    trust,
    expected: {
      backendId: profile.expected.backendId,
      generation: profile.expected.generation,
      protocol: {
        minimum: { ...profile.expected.protocol.minimum },
        maximum: { ...profile.expected.protocol.maximum },
      },
      capabilities: [...profile.expected.capabilities],
    },
    deadlineMs: profile.deadlineMs,
  };
}

export function backendProfilesErrorReport(error) {
  const typed =
    error instanceof BackendProfileError
      ? error
      : new BackendProfileError("backend_profiles_config_unavailable");
  return {
    schemaVersion: BACKEND_PROFILES_SCHEMA_VERSION,
    apiVersion: "dure.backend-profiles/v1",
    kind: "dure.backend_profiles.error",
    error: {
      code: typed.code,
      message: typed.message,
      ...(typed.releases === undefined ? {} : { releases: typed.releases }),
    },
  };
}

/** What a listed profile that pins no host key says, and how to pin one again. */
const pinsNoKey = (id) =>
  `pins no host key; add it again with dure profiles add ${id} --host <SSH host ID>`;

export function formatBackendProfilesReport(report) {
  if (report.kind === "dure.backend_profiles.list") {
    const lines = [`Dure backend profiles: ${report.profiles.length}`];
    for (const profile of report.profiles) {
      const hostName = typeof profile.hostName === "string" ? printableHostText(profile.hostName).trim() : "";
      const kind = hostName ? `${profile.transport.kind}, ${hostName}` : profile.transport.kind;
      lines.push(
        `  ${profile.default ? "*" : "-"} ${profile.id} (${kind})` +
          (profile.hostKeysPinned === false ? `: ${pinsNoKey(profile.id)}` : ""),
      );
    }
    return lines.join("\n");
  }
  const profile = report.profile;
  const sshHost = profile.hostName
    ? formatAppSshHostLabel({ id: profile.hostId, name: profile.hostName })
    : "";
  return [
    `Dure backend profile: ${profile.id}`,
    `  selected by: ${report.selection?.source ?? "explicit show"}`,
    `  transport: ${profile.transport.kind}`,
    ...(sshHost ? [`  ssh host: ${sshHost}`] : []),
    `  auth: ${profile.auth.kind}`,
    `  trust: ${profile.trust.kind}`,
    ...(profile.hostKeysPinned === false ? [`  host keys: ${pinsNoKey(profile.id)}`] : []),
    `  backend: ${profile.expected.backendId}@${shortId(profile.expected.generation)}`,
  ].join("\n");
}
