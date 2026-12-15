import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, isAbsolute, join } from "node:path";
import {
  AppControlClientError,
  appCapabilityFeature,
  requestAppSshHost,
} from "./app-control-client.mjs";
import { ensureAppRoot } from "./app-control-location.mjs";
import { validPingResult } from "./backend-profile-preflight.mjs";
import {
  BACKEND_PROFILES_KIND,
  BACKEND_PROFILES_SCHEMA_VERSION,
  BackendProfileError,
  MAX_BACKEND_PROFILES_READ_BYTES,
  MAX_BACKEND_PROFILES_WRITE_BYTES,
  backendProfilesErrorReport,
  parseBackendProfiles,
  parseProfileId,
  projectBackendProfile,
  reachesSshDestination,
  resolveBackendProfilesPath,
} from "./backend-profiles.mjs";
import {
  pinBackendSshMaterial,
  selectBackendSshMaterial,
} from "./backend-ssh-material.mjs";
import { profileKnownHostsName } from "./backend-ssh-options.mjs";
import {
  BACKEND_SSH_REFERENCES_FILE,
  BACKEND_SSH_REFERENCES_KIND,
  BACKEND_SSH_REFERENCES_SCHEMA_VERSION,
  MAX_BACKEND_SSH_REFERENCES_BYTES,
  parseBackendSshReferenceCatalog,
  resolveBackendSshReferencesFromEnvironment,
} from "./backend-ssh-references.mjs";
import {
  BACKEND_SSH_ROUTES_FILE,
  MAX_BACKEND_SSH_ROUTES_BYTES,
  backendSshRoutesSource,
  parseBackendSshRoutes,
} from "./backend-ssh-routes.mjs";
import {
  describeSshDestination,
  describeSshFailure,
  exchangeOverSshProfile,
} from "./backend-ssh-dial.mjs";
import { BackendTransportError } from "./backend-transport-error.mjs";
import {
  SSH_GATEWAY_CAPABILITY,
  SSH_STDIN_SHELL,
  buildSshCommandArgv,
  exchangeSshBackendRequest,
  performBackendProfileRequest,
} from "./backend-transport.mjs";
import { replaceOwnerStateFile } from "./local-backend.mjs";
import { readOwnerFile } from "./owner-file-read.mjs";
import { isSshHostWord } from "./ssh-config-address.mjs";
import { localBackendErrorReport } from "./local-backend-error.mjs";

const API_VERSION = "dure.backend-profiles/v1";
const HOST_LOOKUP_CAPABILITY = "ssh_hosts.get_v1";
const TRUSTED_KEYS_FEATURE = "trusted_keys_v1";
// What a known_hosts line may carry for a key: no space or line break.
const KEY_TYPE = /^[a-z0-9][a-z0-9@.-]{0,63}$/;
const KEY_BLOB = /^[A-Za-z0-9+/]{16,16384}={0,2}$/;
const FINGERPRINT = /^SHA256:[A-Za-z0-9+/]{43}$/;
const MAX_KNOWN_HOSTS_BYTES = 64 * 1024;
const MAX_REMOTE_DESCRIPTOR_BYTES = 64 * 1024;
const PROBE_DEADLINE_MS = 15_000;
const PROFILE_DEADLINE_MS = 185_000;
const SSH_CONNECT_TIMEOUT_MS = 5_000;
const SSH_MATERIAL_DIRECTORY = "backend-ssh";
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
  const name = profileKnownHostsName(host, port);
  return trust.keys.map(({ keyType, blob }) => `${name} ${keyType} ${blob}\n`).join("");
}

function profileAuth(profileId, host, homeDirectory) {
  if (host.auth === "password") fail("backend_profiles_add_password_auth");
  if (typeof host.keyPath !== "string" || !host.keyPath) {
    return { auth: { kind: "ssh_agent" } };
  }
  return {
    auth: { kind: "identity_file", reference: `credential-profile:${profileId}` },
    keyPath: host.keyPath.startsWith("~/")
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
    deadlineMs: PROFILE_DEADLINE_MS,
  };
}

function catalogSource(profiles, base = {}) {
  return `${JSON.stringify(
    {
      ...base,
      schemaVersion: BACKEND_PROFILES_SCHEMA_VERSION,
      kind: BACKEND_PROFILES_KIND,
      profiles,
    },
    null,
    2,
  )}\n`;
}

function assertDestinationAvailable(catalog, profile) {
  const existing = catalog.profiles.find((candidate) => candidate.id === profile.id);
  if (existing && !reachesSshDestination(existing.transport, profile.transport)) {
    fail("backend_profiles_add_profile_exists");
  }
  return existing;
}

function selectProbeMaterial(knownHostsFile, keyPath, alias) {
  const selected = { knownHostsFile: selectBackendSshMaterial(knownHostsFile) };
  if (keyPath !== undefined) {
    try {
      if (!isAbsolute(keyPath)) throw new Error("relative key path");
      selected.identityFile = selectBackendSshMaterial(keyPath);
    } catch (error) {
      fail("backend_profiles_add_key_unavailable", { cause: error });
    }
  }
  return Object.freeze({
    pin: () => pinBackendSshMaterial(selected),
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

/** Run one command on the host. The pinned key material lives only for the call. */
function runOnHost(profile, references, sshExchange, command, input, options) {
  return exchangeOverSshProfile(
    profile,
    references,
    (material, argvOptions) => buildSshCommandArgv(profile, material, command, argvOptions),
    input,
    { ...options, sshExchange },
  );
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
    fail("backend_profiles_add_ssh_failed", { detail: describeSshFailure(exchange) });
  }
  return parseRemoteDescriptor(exchange.stdout);
}

/** One pass over the host: read what backend it claims to run, then have that
 * exact backend answer. Nothing retries and nothing is installed. */
async function probeBackendIdentity(draft, material, run, sshExchange) {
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
    response = await performBackendProfileRequest(
      candidate,
      { body: { schemaVersion: 1 }, operation: "backend.ping" },
      {
        deadlineMs: PROBE_DEADLINE_MS,
        resolveSshReferences: () => material,
        sshExchange,
      },
    );
  } catch (error) {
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

function writeSshReferences(root, profileId, knownHostsPath, keyPath) {
  const path = join(root, BACKEND_SSH_REFERENCES_FILE);
  const source = readOwnerFile(path, MAX_BACKEND_SSH_REFERENCES_BYTES);
  const references =
    source === null ? new Map() : parseBackendSshReferenceCatalog(source);
  references.set(`known-hosts-profile:${profileId}`, {
    kind: "known_hosts_file",
    path: knownHostsPath,
  });
  const credential = `credential-profile:${profileId}`;
  if (keyPath === undefined) references.delete(credential);
  else references.set(credential, { kind: "identity_file", path: keyPath });
  const next = `${JSON.stringify(
    {
      schemaVersion: BACKEND_SSH_REFERENCES_SCHEMA_VERSION,
      kind: BACKEND_SSH_REFERENCES_KIND,
      references: [...references].map(([reference, entry]) => ({
        reference,
        ...entry,
      })),
    },
    null,
    2,
  )}\n`;
  parseBackendSshReferenceCatalog(next);
  replaceOwnerStateFile(path, next, source);
}

/** Record the alias profile `profileId` follows, or that it follows none. */
function writeSshRoute(root, profileId, alias) {
  const path = join(root, BACKEND_SSH_ROUTES_FILE);
  const source = readOwnerFile(path, MAX_BACKEND_SSH_ROUTES_BYTES);
  const routes = source === null ? new Map() : parseBackendSshRoutes(source);
  if (routes.get(profileId) === alias) return;
  if (alias === undefined) routes.delete(profileId);
  else routes.set(profileId, alias);
  replaceOwnerStateFile(path, backendSshRoutesSource(routes), source);
}

function writeProfile(catalogPath, profile) {
  const source = readOwnerFile(catalogPath, MAX_BACKEND_PROFILES_READ_BYTES);
  if (source === null) fail("backend_profiles_config_missing");
  const existing = assertDestinationAvailable(parseBackendProfiles(source), profile);
  const document = JSON.parse(source);
  const entry = existing?.default ? { ...profile, default: true } : profile;
  const profiles = existing
    ? document.profiles.map((candidate) => (candidate.id === profile.id ? entry : candidate))
    : [...document.profiles, entry];
  const next = catalogSource(profiles, document);
  if (Buffer.byteLength(next, "utf8") > MAX_BACKEND_PROFILES_WRITE_BYTES) {
    fail("backend_profiles_config_too_large");
  }
  const written = parseBackendProfiles(next).profiles.find(
    (candidate) => candidate.id === profile.id,
  );
  replaceOwnerStateFile(catalogPath, next, source);
  return { profile: written, replaced: existing !== undefined };
}

/** Trust material and the route land before the profile, so a reader never
 * finds a profile whose references are missing. */
function persistProfile(root, catalogPath, profile, { knownHosts, keyPath, alias }) {
  const directory = join(root, SSH_MATERIAL_DIRECTORY);
  mkdirSync(directory, { recursive: true, mode: 0o700 });
  const knownHostsPath = join(directory, `${profile.id}.known_hosts`);
  replaceOwnerStateFile(
    knownHostsPath,
    knownHosts,
    readOwnerFile(knownHostsPath, MAX_KNOWN_HOSTS_BYTES),
  );
  writeSshReferences(root, profile.id, knownHostsPath, keyPath);
  writeSshRoute(root, profile.id, alias);
  return writeProfile(catalogPath, profile);
}

/**
 * Open one registered app host for `step` under the profile `profileId` will
 * become. Every refusal that needs no connection happens first, and nothing is
 * written until the step calls `host.pin()`, which verifies the backend now
 * running there and persists its profile. `host.run(command, input, options)`
 * runs one SSH command with the host's checked trust and credentials.
 */
export async function withRegisteredSshHost(
  { profileId, hostId },
  {
    environment = process.env,
    homeDirectory = homedir(),
    loadCatalog,
    lookupHost,
    sshExchange = exchangeSshBackendRequest,
  },
  step,
) {
  parseProfileId(profileId);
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

  const catalogPath = resolveBackendProfilesPath({ environment });
  const root = dirname(catalogPath);
  ensureAppRoot(root);
  const probeDirectory = mkdtempSync(join(root, ".backend-ssh-probe-"));
  try {
    const candidateKnownHosts = join(probeDirectory, "known_hosts");
    writeFileSync(candidateKnownHosts, knownHosts, { mode: 0o600, flag: "wx" });
    const material = selectProbeMaterial(candidateKnownHosts, keyPath, alias);
    const run = (command, input, options) =>
      runOnHost(draft, material, sshExchange, command, input, options);
    return await step({
      run,
      pin: async () => {
        const verified = await probeBackendIdentity(draft, material, run, sshExchange);
        const { profile, replaced } = persistProfile(root, catalogPath, verified, {
          knownHosts,
          keyPath,
          alias,
        });
        return {
          schemaVersion: 1,
          apiVersion: API_VERSION,
          kind: "dure.backend_profiles.add",
          hostId,
          replaced,
          profile: projectBackendProfile(profile),
        };
      },
    });
  } finally {
    rmSync(probeDirectory, { recursive: true, force: true });
  }
}

/**
 * Open the host profile `profileId` reaches, with only that profile's own
 * known_hosts file and credential, for `step`, as `withRegisteredSshHost`
 * opens a registered app host. Neither the app nor the person's known_hosts
 * is read, and of the SSH config only the HostName and Port of the alias the
 * profile may follow. No trust material is written:
 * `host.pin()` verifies the backend now running there and rewrites only that
 * profile's backend identity. `host.pinned` is the identity it pins until
 * then; `host.pin({ backendId })` refuses a backend with another ID before
 * writing anything.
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
    { auth: profile.auth, profileId, trust: profile.trust },
    environment,
  );
  const run = (command, input, options) =>
    runOnHost(profile, material, sshExchange, command, input, options);
  return step({
    run,
    destination: describeSshDestination(profile.transport),
    pinned: { backendId: profile.expected.backendId, generation: profile.expected.generation },
    pin: async ({ backendId } = {}) => {
      const verified = await probeBackendIdentity(profile, material, run, sshExchange);
      if (backendId !== undefined && verified.expected.backendId !== backendId) {
        fail("backend_profiles_repin_other_backend", {
          detail: `it runs ${verified.expected.backendId}, not ${backendId}, and nothing was written`,
        });
      }
      const { profile: written, replaced } = writeProfile(catalogPath, verified);
      return {
        schemaVersion: 1,
        apiVersion: API_VERSION,
        kind: "dure.backend_profiles.add",
        hostId: null,
        replaced,
        profile: projectBackendProfile(written),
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
 * one: what the profile trusts is that host key and credential.
 */
export function repinSshBackendProfile(request, dependencies) {
  return withPinnedProfileHost(request, dependencies, async (host) => {
    const { profile } = await host.pin({ backendId: host.pinned.backendId });
    return {
      schemaVersion: 1,
      apiVersion: API_VERSION,
      kind: "dure.backend_profiles.repin",
      destination: host.destination,
      previousGeneration: host.pinned.generation,
      profile,
    };
  });
}

/** A refusal from the app or from the SSH transport keeps its own code, such
 * as an SSH config alias that names no address. */
export function backendProfileAddErrorReport(error) {
  if (error?.name === "LocalBackendError") return localBackendErrorReport(error);
  if (error instanceof AppControlClientError || error instanceof BackendTransportError) {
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
      : `Pinned backend profile ${id} to the backend now running on ${report.destination}`,
    `  backend: ${expected.backendId}@${expected.generation}`,
    `  capabilities: ${expected.capabilities.length}`,
    `Use it with --backend ${id}, for example: dure runs list --backend ${id}`,
  ].join("\n");
}

export function formatBackendProfileAddReport(report) {
  const { id, expected } = report.profile;
  return [
    `${report.replaced ? "Refreshed" : "Added"} backend profile ${id} for SSH host ${report.hostId}`,
    `  backend: ${expected.backendId}@${expected.generation}`,
    `  capabilities: ${expected.capabilities.length}`,
    `Use it with --backend ${id}, for example: dure runs list --backend ${id}`,
  ].join("\n");
}
