import { mkdtempSync, realpathSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, isAbsolute, join, resolve } from "node:path";
import {
  AppControlClientError,
  appCapabilityFeature,
  requestAppProfilePin,
  requestAppSshHost,
} from "./app-control-client.mjs";
import { appRootDirectory, ensureAppRoot } from "./app-control-location.mjs";
import {
  AUTOMATIC_REPIN_REFUSALS,
  automaticRepinRefusal,
  observeBackendInstance,
  pinnedInstance,
  recordPinnedInstance,
} from "./backend-instance.mjs";
import { backendIsGone } from "./backend-gone.mjs";
import { validPingResult } from "./backend-profile-preflight.mjs";
import { isDureSshHostIdV1 } from "./contracts/protocol-identity.mjs";
import {
  assertDestinationAvailable,
  catalogSource,
  persistProfile,
  pinKnownHosts,
  writeProfile,
} from "./backend-profile-files.mjs";
import {
  BackendProfileError,
  MAX_BACKEND_PROFILES_READ_BYTES,
  backendProfilesErrorReport,
  parseBackendProfiles,
  parseProfileId,
  projectBackendProfile,
  resolveBackendProfilesPath,
  sshProfileReferences,
} from "./backend-profiles.mjs";
import {
  pinBackendSshMaterial,
  removeFolder,
  selectBackendSshMaterial,
  selectKnownHosts,
} from "./backend-ssh-material.mjs";
import { pinnedCopy, profileKnownHostsName } from "./backend-ssh-options.mjs";
import { resolveBackendSshReferencesFromEnvironment } from "./backend-ssh-references.mjs";
import {
  describeSshDestination,
  describeSshFailure,
  exchangeOverSshProfile,
  isExplained,
  sshRefusal,
} from "./backend-ssh-dial.mjs";
import { BackendTransportError } from "./backend-transport-error.mjs";
import {
  SSH_GATEWAY_CAPABILITY,
  SSH_STDIN_SHELL,
  buildSshCommandArgv,
  exchangeSshBackendRequest,
  performBackendProfileRequest,
  BACKEND_WORKFLOW_DEADLINE_MS,
} from "./backend-transport.mjs";
import { readOwnerFile } from "./owner-file-read.mjs";
import { isSshHostWord } from "./ssh-config-address.mjs";
import { localBackendErrorReport } from "./local-backend-error.mjs";
import { shortId } from "./short-id.mjs";
import { formatAppSshHostLabel, SshHostSelectionError } from "./ssh-host-selection.mjs";

const API_VERSION = "dure.backend-profiles/v1";
const HOST_LOOKUP_CAPABILITY = "ssh_hosts.get_v1";
const TRUSTED_KEYS_FEATURE = "trusted_keys_v1";
const PROFILE_PINS_FEATURE = "profile_pins_v1";
// What a known_hosts line may carry for a key: no space or line break.
const KEY_TYPE = /^[a-z0-9][a-z0-9@.-]{0,63}$/;
const KEY_BLOB = /^[A-Za-z0-9+/]{16,16384}={0,2}$/;
const FINGERPRINT = /^SHA256:[A-Za-z0-9+/]{43}$/;
const MAX_REMOTE_DESCRIPTOR_BYTES = 64 * 1024;
const PROBE_DEADLINE_MS = 15_000;
const SSH_CONNECT_TIMEOUT_MS = 5_000;
const SUPPORTED_PROTOCOL = Object.freeze({
  minimum: Object.freeze({ major: 1, minor: 0 }),
  maximum: Object.freeze({ major: 1, minor: 0 }),
});
const REMOTE_DESCRIPTOR_ABSENT = "absent";
const READ_REMOTE_DESCRIPTOR_SCRIPT = `descriptor="$HOME/.dure/backend/control-plane.json"
if [ -r "$descriptor" ]; then cat "$descriptor"; else printf '${REMOTE_DESCRIPTOR_ABSENT}\\n'; fi
`;

function fail(code, options) {
  throw new BackendProfileError(code, options);
}

/** `dure profiles add <id> --host <app host id>`, or null when malformed. */
export function parseBackendProfileAddArguments(args) {
  const flag = args.indexOf("--host");
  const hostId = args[flag + 1];
  const positional = args.filter((_, index) => index !== flag && index !== flag + 1);
  if (
    flag < 0 ||
    hostId === undefined ||
    hostId.startsWith("-") ||
    positional.length !== 1 ||
    positional[0].startsWith("-")
  ) {
    return null;
  }
  return { profileId: positional[0], hostId };
}

/** Read one registered host from the app that owns the SSH host registry,
 * with `trust`: the keys the app trusts for it, or why there are none, and
 * `followsSshConfig` from an app whose connections to it follow its
 * `sshConfigAlias`. */
export async function lookupAppSshHost(hostId, { descriptor, fetchImpl } = {}) {
  if (descriptor && !appCapabilityFeature(descriptor, HOST_LOOKUP_CAPABILITY, TRUSTED_KEYS_FEATURE)) {
    throw new AppControlClientError(
      "client_capability_missing",
      `Update the running Dure app; ${HOST_LOOKUP_CAPABILITY} with ${TRUSTED_KEYS_FEATURE} is required.`,
    );
  }
  const payload = await requestAppSshHost(hostId, { descriptor, fetchImpl });
  if (!validTrust(payload.trust)) {
    throw new AppControlClientError(
      "client_response_invalid",
      "The Dure app did not say which keys it trusts for that SSH host.",
    );
  }
  if (!validRoute(payload.host)) {
    throw new AppControlClientError(
      "client_response_invalid",
      "The Dure app named an SSH config alias for that SSH host that ssh cannot take.",
    );
  }
  return { ...payload.host, trust: payload.trust };
}

/**
 * Has the app pin a profile's host keys (#2232): `request` names the
 * registered host, the profile, and the known_hosts name and fingerprints
 * the backend was verified with. Resolves the keys it pinned, or null from an
 * app without `profile_pins_v1`, which leaves the pin to this CLI. An app
 * that has it either pins or refuses; this CLI never writes the copy then.
 */
export function pinAppSshHostKeys(request, { descriptor, fetchImpl } = {}) {
  if (!appCapabilityFeature(descriptor, HOST_LOOKUP_CAPABILITY, PROFILE_PINS_FEATURE)) {
    return Promise.resolve(null);
  }
  return requestAppProfilePin(request, { descriptor, fetchImpl });
}

/** An app before `followsSshConfig` says nothing of it: its Hosts are
 * dialled at their saved address, and so are their profiles. */
function validRoute({ followsSshConfig, sshConfigAlias }) {
  return (
    followsSshConfig === undefined ||
    followsSshConfig === false ||
    (followsSshConfig === true && isSshHostWord(sshConfigAlias))
  );
}

/** The alias a profile for `host` follows when it dials, as the app's own
 * connections to that Host do. */
function followedAlias(host) {
  return host.followsSshConfig === true ? host.sshConfigAlias : undefined;
}

const matches = (pattern, value) => typeof value === "string" && pattern.test(value);

/** Whether `trust` is an answer this CLI can pin keys from, or pass on. */
function validTrust(trust) {
  if (trust?.state === "trusted") {
    return Array.isArray(trust.keys) && trust.keys.every((key) =>
      matches(KEY_TYPE, key?.keyType) &&
      matches(KEY_BLOB, key?.blob) &&
      matches(FINGERPRINT, key?.fingerprint));
  }
  return trust?.state === "untrusted" && typeof trust.advice === "string";
}

/** The known_hosts lines a profile pins: the keys the app trusts for the Host
 * where its connections look them up (the alias's `HostKeyAlias`, the files
 * `ssh -G` names, revoked keys), filed under the Host's saved address
 * (`profileKnownHostsName`), since the profile's ssh reads no SSH config. No
 * certificate authority is among them. */
function pinnedKnownHosts({ host, port, trust }) {
  if (trust.state !== "trusted" || trust.keys.length === 0) {
    fail(
      trust.refusal?.reason === "certificateAuthority"
        ? "backend_profiles_add_host_key_certified_only"
        : "backend_profiles_add_host_key_unknown",
      { detail: trust.advice },
    );
  }
  return pinnedCopy(profileKnownHostsName(host, port), trust.keys);
}

/** A path as the file system resolves it, or as given where nothing is there yet. */
function realPath(path) {
  try {
    return realpathSync(path);
  } catch {
    return resolve(path);
  }
}

/** The app takes a key it stops trusting out of the copies in its own Dure
 * home only, so a profile is pinned only where the app it asks keeps them
 * (#2232). */
function assertAppKeepsTheCopies(root, environment, homeDirectory) {
  const appRoot = appRootDirectory(environment, homeDirectory);
  if (realPath(root) !== realPath(appRoot)) {
    fail("backend_profiles_add_home_mismatch", {
      detail: `this CLI keeps backend profiles in ${root}, and the Dure app it asks keeps its SSH trust in ${appRoot}`,
    });
  }
}

function profileAuth(profileId, host, homeDirectory) {
  if (host.auth === "password") fail("backend_profiles_add_password_auth");
  if (typeof host.keyPath !== "string" || !host.keyPath) {
    return { auth: { kind: "ssh_agent" } };
  }
  return {
    auth: { kind: "identity_file", reference: `credential-profile:${profileId}` },
    keyPath: host.keyPath.startsWith("~/") || (process.platform === "win32" && host.keyPath.startsWith("~\\"))
      ? join(homeDirectory, host.keyPath.slice(2))
      : host.keyPath,
  };
}

function sshProfile(profileId, host, auth, endpoint, expected) {
  return {
    id: profileId,
    transport: {
      kind: "ssh",
      host: host.host,
      port: host.port,
      user: host.user,
      endpoint,
      batchMode: true,
      strictHostKeyChecking: "yes",
      connectTimeoutMs: SSH_CONNECT_TIMEOUT_MS,
    },
    auth,
    trust: { kind: "known_hosts", reference: `known-hosts-profile:${profileId}` },
    expected,
    deadlineMs: BACKEND_WORKFLOW_DEADLINE_MS,
  };
}

function selectProbeMaterial(knownHostsFile, keyPath, alias, environment) {
  const selected = { knownHostsFile: selectKnownHosts(knownHostsFile, environment) };
  if (keyPath !== undefined) {
    try {
      if (!isAbsolute(keyPath)) throw new Error("relative key path");
      selected.identityFile = selectBackendSshMaterial(keyPath);
    } catch (error) {
      fail("backend_profiles_add_key_unavailable", { cause: error });
    }
  }
  return Object.freeze({
    pin: () => pinBackendSshMaterial(selected, environment),
    ...(alias === undefined ? {} : { route: Object.freeze({ sshConfigAlias: alias }) }),
  });
}

function parseRemoteDescriptor(stdout) {
  const text = stdout.toString("utf8").trim();
  if (text === REMOTE_DESCRIPTOR_ABSENT) {
    fail("backend_profiles_add_no_backend", {
      detail: "no backend descriptor on the host",
    });
  }
  let value;
  try {
    value = JSON.parse(text);
  } catch {
    value = null;
  }
  if (
    typeof value?.backendId !== "string" ||
    typeof value.generation !== "string" ||
    typeof value.socketPath !== "string" ||
    !value.socketPath.startsWith("/")
  ) {
    fail("backend_profiles_add_no_backend", {
      detail: "unreadable backend descriptor on the host",
    });
  }
  return value;
}

/**
 * How an opened host is dialled over `profile` and the key material
 * `references`: `run(command, input, options)` runs one command there, and
 * `request(candidate, requestOptions, options)` asks its backend. Each waits
 * for `beforeDial` first, which refuses by throwing, and pins the material
 * only for its call.
 */
function hostDials(profile, references, sshExchange, beforeDial = async () => {}) {
  return {
    run: async (command, input, options) => {
      await beforeDial();
      return exchangeOverSshProfile(
        profile,
        references,
        (material, argvOptions) => buildSshCommandArgv(profile, material, command, argvOptions),
        input,
        { ...options, sshExchange },
      );
    },
    request: async (candidate, requestOptions, options) => {
      await beforeDial();
      return performBackendProfileRequest(candidate, requestOptions, {
        ...options,
        resolveSshReferences: () => references,
        sshExchange,
      });
    },
  };
}

async function readRemoteDescriptor(run) {
  const exchange = await run(
    SSH_STDIN_SHELL,
    Buffer.from(READ_REMOTE_DESCRIPTOR_SCRIPT, "utf8"),
    {
      deadlineMs: PROBE_DEADLINE_MS,
      maxResponseBytes: MAX_REMOTE_DESCRIPTOR_BYTES,
    },
  );
  if (exchange?.kind !== "success") {
    fail("backend_profiles_add_ssh_failed", {
      detail: describeSshFailure(exchange), explained: isExplained(exchange),
      refused: sshRefusal(exchange),
    });
  }
  return parseRemoteDescriptor(exchange.stdout);
}

/** One pass over the host's `dials`: read what backend it claims to run, then
 * have that exact backend answer. Nothing retries and nothing is installed. */
async function probeBackendIdentity(draft, { run, request }) {
  const descriptor = await readRemoteDescriptor(run);
  const candidate = {
    ...draft,
    transport: {
      ...draft.transport,
      endpoint: { kind: "unix_socket", path: descriptor.socketPath },
    },
    expected: {
      backendId: descriptor.backendId,
      generation: descriptor.generation,
      protocol: SUPPORTED_PROTOCOL,
      capabilities: [SSH_GATEWAY_CAPABILITY],
    },
  };
  let response;
  try {
    response = await request(
      candidate,
      { body: { schemaVersion: 1 }, operation: "backend.ping" },
      { deadlineMs: PROBE_DEADLINE_MS },
    );
  } catch (error) {
    // Refused before it dialled, as when the app's keys changed: not a
    // backend that failed to answer.
    if (!(error instanceof BackendTransportError)) throw error;
    fail("backend_profiles_add_no_backend", {
      cause: error,
      detail: typeof error?.code === "string" ? error.code : "request failed",
    });
  }
  if (!validPingResult(response.result)) {
    fail("backend_profiles_add_no_backend", { detail: "malformed backend reply" });
  }
  return {
    ...candidate,
    expected: {
      backendId: response.backend.id,
      generation: response.backend.generation,
      protocol: SUPPORTED_PROTOCOL,
      capabilities: response.backend.capabilities,
    },
  };
}

/**
 * Open one registered app host for `step` under the profile `profileId` will
 * become. Every refusal that needs no connection happens first, and nothing is
 * written until the step calls `host.pin()`, which verifies the backend now
 * running there and persists its profile, linked to that Host.
 * After pinning, `host.request` reaches `host.profile` through the same checked connection settings.
 * `host.run(command, input, options)` runs one SSH command with the host's
 * checked trust and credentials. The app is asked for the Host's keys again
 * before every connection: once they change, nothing more is dialled.
 * `pinHostKeys` has the app pin them as the profile's copy
 * (`pinAppSshHostKeys`); where it resolves null, an app before that, this CLI
 * writes the copy and asks again on each side of the write.
 */
export async function withRegisteredSshHost(
  { profileId, hostId },
  {
    environment = process.env,
    homeDirectory = homedir(),
    loadCatalog,
    lookupHost,
    pinHostKeys,
    sshExchange = exchangeSshBackendRequest,
  },
  step,
) {
  parseProfileId(profileId);
  if (!isDureSshHostIdV1(hostId)) fail("backend_profiles_add_host_invalid");
  const catalogPath = resolveBackendProfilesPath({ environment });
  const root = dirname(catalogPath);
  assertAppKeepsTheCopies(root, environment, homeDirectory);
  const host = await lookupHost(hostId);
  const { auth, keyPath } = profileAuth(profileId, host, homeDirectory);
  const draft = sshProfile(
    profileId,
    host,
    auth,
    { kind: "tcp", host: "127.0.0.1", port: 1 },
    {
      backendId: "unprobed",
      generation: "unprobed",
      protocol: SUPPORTED_PROTOCOL,
      capabilities: [],
    },
  );
  parseBackendProfiles(catalogSource([draft]));
  assertDestinationAvailable(await loadCatalog(), draft);
  const knownHosts = pinnedKnownHosts(host);
  const alias = followedAlias(host);
  // A key the person stops trusting meanwhile is never pinned, and no new
  // connection uses it.
  const stillTrusted = async () => {
    if (pinnedKnownHosts(await lookupHost(hostId)) !== knownHosts) {
      fail("backend_profiles_add_host_key_changed", {
        detail: "the profile was not added or refreshed",
      });
    }
  };
  const pinned = {
    hostId,
    profileId,
    name: profileKnownHostsName(host.host, host.port),
    fingerprints: host.trust.keys.map((key) => key.fingerprint),
  };
  // The app pins the keys it trusts now, under its own trust lock; an app
  // before that leaves it to this CLI, which asks it on both sides. Which one
  // is the app's to say, so every caller that pins passes `pinHostKeys`.
  const pin = async (path) => {
    if (typeof pinHostKeys !== "function") {
      throw new TypeError("withRegisteredSshHost pins only through pinHostKeys");
    }
    const pinnedByApp = await pinHostKeys(pinned);
    if (pinnedByApp === null) return pinKnownHosts(path, knownHosts, stillTrusted);
    const fingerprints = pinnedByApp.keys.map((key) => key.fingerprint);
    if (fingerprints.join("\n") !== pinned.fingerprints.join("\n")) {
      throw new AppControlClientError(
        "client_response_invalid",
        "The Dure app pinned other keys than the ones this profile was verified with.",
      );
    }
  };

  ensureAppRoot(root);
  const probeDirectory = mkdtempSync(join(root, ".backend-ssh-probe-"));
  try {
    const candidateKnownHosts = join(probeDirectory, "known_hosts");
    writeFileSync(candidateKnownHosts, knownHosts, { mode: 0o600, flag: "wx" });
    const material = selectProbeMaterial(candidateKnownHosts, keyPath, alias, environment);
    const dials = hostDials(draft, material, sshExchange, stillTrusted);
    const hostName = typeof host.name === "string" && host.name.trim() ? host.name.trim() : undefined;
    let pinnedProfile;
    return await step({
      ...dials,
      get profile() { return pinnedProfile; },
      hostName,
      pin: async () => {
        const verified = await probeBackendIdentity(draft, dials);
        const running = await observeBackendInstance({
          profile: verified, request: dials.request, environment, deadlineMs: PROBE_DEADLINE_MS,
        });
        const { profile, replaced, hostLinked } = await persistProfile(root, catalogPath, verified, {
          knownHosts,
          keyPath,
          alias,
          hostId,
          pin,
        });
        pinnedProfile = verified;
        recordPinnedInstance(root, profile.id, {
          generation: verified.expected.generation, ...running, update: null,
        });
        return {
          schemaVersion: 1,
          apiVersion: API_VERSION,
          kind: "dure.backend_profiles.add",
          hostId,
          ...(hostName ? { hostName } : {}),
          hostLinked,
          replaced,
          profile: projectBackendProfile(profile),
        };
      },
    });
  } finally {
    removeFolder(probeDirectory);
  }
}

/**
 * Open the host profile `profileId` reaches, with only that profile's own
 * known_hosts file and credential, for `step`, as `withRegisteredSshHost`
 * opens a registered app host. Neither the app nor the person's known_hosts
 * is read, and of the SSH config only the HostName and Port of the alias the
 * profile may follow. `host.request` asks the backend `host.profile` pins,
 * as `dials.request` does. No trust material is written:
 * `host.pin()` verifies the backend now running there and rewrites only that
 * profile's backend identity, then records on the profile's Host link which
 * instance and release it reached. `host.pinned` is the identity it pins
 * until then, with the instance its last pin recorded;
 * `host.pin({ backendId, admit })` refuses a backend with another ID, or one
 * `admit(running)` refuses by throwing, before writing anything. What `admit`
 * answers is recorded as the update that pin followed.
 */
export async function withPinnedProfileHost(
  { profileId },
  { environment = process.env, sshExchange = exchangeSshBackendRequest },
  step,
) {
  parseProfileId(profileId);
  const catalogPath = resolveBackendProfilesPath({ environment });
  const source = readOwnerFile(catalogPath, MAX_BACKEND_PROFILES_READ_BYTES);
  if (source === null) fail("backend_profiles_config_missing");
  const profile = parseBackendProfiles(source).profiles.find((candidate) => candidate.id === profileId);
  if (!profile) fail("backend_profiles_selection_not_found");
  if (profile.transport.kind !== "ssh" || profile.trust.kind !== "known_hosts") {
    fail("backend_profiles_update_not_ssh");
  }
  const material = resolveBackendSshReferencesFromEnvironment(
    sshProfileReferences(profile),
    environment,
  );
  const dials = hostDials(profile, material, sshExchange);
  const root = dirname(catalogPath);
  return step({
    run: dials.run,
    request: dials.request,
    profile,
    destination: describeSshDestination(profile.transport),
    pinned: {
      backendId: profile.expected.backendId,
      generation: profile.expected.generation,
      instance: pinnedInstance(root, profile),
    },
    pin: async ({ backendId, admit = () => null } = {}) => {
      const verified = await probeBackendIdentity(profile, dials);
      if (backendId !== undefined && verified.expected.backendId !== backendId) {
        fail("backend_profiles_repin_other_backend", {
          detail: `it runs ${verified.expected.backendId}, not ${backendId}, and nothing was written`,
        });
      }
      const running = await observeBackendInstance({
        profile: verified, request: dials.request, environment, deadlineMs: PROBE_DEADLINE_MS,
      });
      // A profile that already pins the backend running there follows no
      // update, and keeps the one it followed last.
      const update = verified.expected.generation === profile.expected.generation
        ? undefined
        : admit(running);
      // The profile it pins again, never one put back after its removal.
      const { profile: written, replaced } = writeProfile(catalogPath, verified, { replaceOnly: true });
      recordPinnedInstance(root, profileId, { generation: verified.expected.generation, ...running, update });
      return {
        schemaVersion: 1,
        apiVersion: API_VERSION,
        kind: "dure.backend_profiles.add",
        hostId: null,
        replaced,
        profile: projectBackendProfile(written),
        ...(update ? { update } : {}),
      };
    },
  });
}

/** Verify and persist an SSH backend profile for a backend already running
 * on one registered app host. */
export function addSshBackendProfile(request, dependencies) {
  return withRegisteredSshHost(request, dependencies, (host) => host.pin());
}

/**
 * Pin profile `profileId` to the backend now running on its host, after that
 * backend was replaced there, for example by an update from another computer
 * (#1932). It connects as `dure backend update` does, with only the profile's
 * own host key and credential, and installs nothing. A backend that reports
 * another ID than the profile pins is refused. Every Dure control plane
 * reports the same one, so a Dure reinstalled there is pinned like an updated
 * one: what the profile trusts is that host key and credential. Where none
 * answers, it says whether Dure is gone from that host (`backendIsGone`).
 */
export function repinSshBackendProfile({ ifUpdated = false, ...request }, dependencies) {
  return withPinnedProfileHost(request, dependencies, async (host) => {
    const { profile, update } = await host.pin({
      backendId: host.pinned.backendId,
      ...(ifUpdated ? { admit: (running) => admitUpdate(host.pinned.instance, running) } : {}),
    }).catch(async (error) => {
      if (error?.code === "backend_profiles_add_no_backend" && (await backendIsGone(host.run))) {
        fail("backend_profiles_repin_gone", { cause: error });
      }
      throw error;
    });
    return {
      schemaVersion: 1,
      apiVersion: API_VERSION,
      kind: "dure.backend_profiles.repin",
      destination: host.destination,
      previousGeneration: host.pinned.generation,
      profile,
      ...(update === undefined ? {} : { update }),
    };
  });
}

/**
 * `dure backend repin --if-updated`: the backend now `running` may be pinned
 * by itself only as the instance the last pin recorded, on the same or a
 * newer release, which is how another computer's update leaves it. Answers
 * that update; refuses anything else, naming the check that failed.
 */
function admitUpdate(pinned, running) {
  const refusal = automaticRepinRefusal(pinned, running);
  if (refusal !== null) {
    const older = refusal === AUTOMATIC_REPIN_REFUSALS.olderRelease;
    fail(refusal, {
      detail: older ? `it runs Dure ${running.release}, and this profile pinned ${pinned.release}` : undefined,
      releases: older ? { running: running.release, pinned: pinned.release } : undefined,
    });
  }
  return { fromRelease: pinned.release, toRelease: running.release, atMs: Date.now() };
}

/** What an automatic re-pin followed: an update, or the same release begun again. */
function updateNote(update) {
  if (!update) return "";
  return update.fromRelease === update.toRelease
    ? `, the same install on Dure ${update.toRelease}`
    : `, updated from Dure ${update.fromRelease} to ${update.toRelease}`;
}

/** A refusal from the app or from the SSH transport keeps its own code, such
 * as an SSH config alias that names no address. */
export function backendProfileAddErrorReport(error) {
  if (error?.name === "LocalBackendError") return localBackendErrorReport(error);
  if (
    error instanceof AppControlClientError ||
    error instanceof BackendTransportError ||
    error instanceof SshHostSelectionError
  ) {
    return {
      schemaVersion: 1,
      apiVersion: API_VERSION,
      kind: "dure.backend_profiles.error",
      error: { code: error.code, message: error.message },
    };
  }
  return backendProfilesErrorReport(error);
}

export function formatBackendProfileRepinReport(report) {
  const { id, expected } = report.profile;
  return [
    report.previousGeneration === expected.generation
      ? `Backend profile ${id} already pins the backend running on ${report.destination}`
      : `Pinned backend profile ${id} to the backend now running on ${report.destination}${updateNote(report.update)}`,
    `  backend: ${expected.backendId}@${shortId(expected.generation)}`,
    `  capabilities: ${expected.capabilities.length}`,
    `Use it with --backend ${id}, for example: dure runs list --backend ${id}`,
  ].join("\n");
}

/** The line a report adds when the profile was written but its Host's link
 * was not. */
export function hostLinkLines(report) {
  const host = formatAppSshHostLabel({ id: report.hostId, name: report.hostName });
  return report.hostLinked === false
    ? [`  not recorded as the backend of SSH host ${host}: it is found by its address`]
    : [];
}

export function formatBackendProfileAddReport(report) {
  const { id, expected } = report.profile;
  const host = formatAppSshHostLabel({ id: report.hostId, name: report.hostName });
  return [
    `${report.replaced ? "Refreshed" : "Added"} backend profile ${id} for SSH host ${host}`,
    ...hostLinkLines(report),
    `  backend: ${expected.backendId}@${shortId(expected.generation)}`,
    `  capabilities: ${expected.capabilities.length}`,
    `Use it with --backend ${id}, for example: dure runs list --backend ${id}`,
  ].join("\n");
}
