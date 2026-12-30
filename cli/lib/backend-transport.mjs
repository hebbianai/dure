import { localEndpointSupported, sshProfileReferences } from "./backend-profiles.mjs";
import {
  sshFailureDetails,
  exchangeOverSshProfile,
  isSshDestination,
  savedSshDestination,
} from "./backend-ssh-dial.mjs";
import { PROFILE_SSH_OPTIONS, sshOptionPath } from "./backend-ssh-options.mjs";
import { controlPlaneProgram } from "./program-launch.mjs";
import { exchangeCommandStdio } from "./backend-ssh-stdio.mjs";
import { MAX_ACCEPTED_BACKEND_CAPABILITIES_V1 } from "./backend-capabilities.mjs";
import {
  BackendTransportError,
  environmentRecipeRefusalDetails,
  integrationRefusalDetails,
  remoteRefusalDetails,
  saysWhatToDo,
  validTransportToken as validToken,
} from "./backend-transport-error.mjs";
import { moveBackgroundDetails } from "./contracts/move-background-details.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { record } from "./contracts/wire-validation.mjs";
import { randomUUID } from "node:crypto";
import { readFileSync } from "node:fs";
import { gatewayArguments, localReply, ownerOnlySocket } from "./backend-local-reply.mjs";
import { isAbsolute } from "node:path";
import { isReadable } from "node:stream";
import { TextDecoder } from "node:util";

export { BackendTransportError };

export const AGENT_PERSON_INPUT_CAPABILITY = "agent_conversation.person_input.v1";
const TURN_INPUT_OPERATIONS = new Set([
  "agent_conversation.start_turn", "agent_conversation.steer_turn",
  "agent_conversation.enqueue_turn", "agent_conversation.deliver_input",
]);

export function takesPersonInputOrigin(operation, capabilities) {
  return TURN_INPUT_OPERATIONS.has(operation) && capabilities.includes(AGENT_PERSON_INPUT_CAPABILITY);
}

export const BACKEND_TRANSPORT_SCHEMA_VERSION = 1;
export const BACKEND_TRANSPORT_API_VERSION = "dure.backend-transport/v1";
export const MAX_BACKEND_TRANSPORT_REQUEST_BYTES = 256 * 1024;
export const MAX_BACKEND_TRANSPORT_RESPONSE_BYTES = 256 * 1024;

const MAX_TOKEN_LENGTH = 128;
const MAX_MESSAGE_LENGTH = 512;
// A fixed command an SSH server hands to the login shell; well below ARG_MAX.
const MAX_REMOTE_COMMAND_LENGTH = 4096;
const MAX_PATH_LENGTH = 1_024;
const MAX_CLOCK_SKEW_MS = 60_000;
const MAX_BACKEND_TRANSPORT_LARGE_RESPONSE_BYTES = 2 * 1024 * 1024;
/** The command a host's backend is reached through. */
export const DURE_CONTROL_PLANE_GATEWAY = "~/.local/bin/dure-control-plane";
export const SSH_GATEWAY_CAPABILITY = "backend.transport.ssh_gateway";
/** What the gateway on a profile's host exits with when another generation of
 * the backend replaced the one the profile pins (#1932). dure-app-protocol
 * embeds the same JSON integer for the gateway that sends it. */
const GATEWAY_BACKEND_REPLACED_STATUS = JSON.parse(
  readFileSync(new URL("./backend-gateway-replaced-status.json", import.meta.url), "utf8"),
);
/** What the gateway on this Windows computer exits with when only one side runs
 * as administrator, or in a sandbox. The same integer, embedded there. */
const GATEWAY_OTHER_RIGHTS_STATUS = JSON.parse(
  readFileSync(new URL("./backend-gateway-other-rights-status.json", import.meta.url), "utf8"),
);
const GENERATION = /^[A-Za-z0-9](?:[A-Za-z0-9._:-]{0,126}[A-Za-z0-9])?$/;
const OPERATION_DISPOSITIONS = new Set([
  "unassigned",
  "stale_generation",
  "retry_same",
  "terminal",
]);

function fail(code, options) {
  throw new BackendTransportError(code, options);
}

/** The backend `profile` pins was replaced on its host: the gateway there said
 * so, or the same backend answered at another generation. An SSH profile can
 * be pinned to the new one. */
function failBackendReplaced(profile) {
  fail("backend_transport_generation_mismatch", {
    details:
      profile.transport.kind === "ssh"
        ? { nextStep: `Run \`dure backend repin ${profile.id}\` to pin the backend running there now` }
        : undefined,
  });
}

/** The backend `profile` reaches lacks something the request needs, which an
 * older release explains. The error says which backend, and the CLI's report
 * says what to do about its release (backend-request-failure.mjs, #1995): this
 * module is also copied into each provider's integration folder, which knows
 * no release. */
function failBackendLacks(profile, code, details) {
  const lackedBy = {
    id: profile.id,
    transport: { kind: profile.transport.kind },
    expected: { generation: profile.expected.generation },
  };
  fail(code, { details: { ...details, lackedBy } });
}

/** Whether a failed exchange is the gateway saying the backend was replaced.
 * Only the gateway's own command gives that status meaning. */
function gatewayFoundReplacement(profile, exchange) {
  return (
    ((profile.transport.kind === "ssh" && profile.transport.endpoint.kind === "unix_socket") ||
      (profile.transport.kind === "local" && profile.transport.endpoint.kind === "windows_named_pipe")) &&
    exchange?.kind === "nonzero" &&
    !exchange.signal &&
    exchange.code === GATEWAY_BACKEND_REPLACED_STATUS
  );
}

function assertRecord(value, code = "backend_transport_malformed_response") {
  if (!record(value)) fail(code);
}

function assertOnlyKeys(value, allowed) {
  for (const key of Object.keys(value)) {
    if (!allowed.has(key)) fail("backend_transport_malformed_response");
  }
}

function validGeneration(value) {
  return (
    typeof value === "string" &&
    value.length > 0 &&
    value.length <= MAX_TOKEN_LENGTH &&
    GENERATION.test(value)
  );
}

function validMessage(value) {
  return (
    typeof value === "string" &&
    value.length > 0 &&
    value.length <= MAX_MESSAGE_LENGTH &&
    !/[\u0000-\u001f\u007f]/.test(value)
  );
}

function validOperationDisposition(value) {
  return OPERATION_DISPOSITIONS.has(value);
}

function validProtocolVersion(value) {
  return (
    record(value) &&
    Object.keys(value).every((key) => key === "major" || key === "minor") &&
    Number.isSafeInteger(value.major) &&
    value.major >= 0 &&
    value.major <= 65_535 &&
    Number.isSafeInteger(value.minor) &&
    value.minor >= 0 &&
    value.minor <= 65_535
  );
}

function compareVersions(left, right) {
  return left.major === right.major
    ? left.minor - right.minor
    : left.major - right.major;
}

function parseCapabilities(value) {
  if (
    !Array.isArray(value) ||
    value.length > MAX_ACCEPTED_BACKEND_CAPABILITIES_V1 ||
    value.some((capability) => !validToken(capability)) ||
    new Set(value).size !== value.length
  ) {
    fail("backend_transport_malformed_response");
  }
  return [...value].sort();
}

function normalizeRequiredCapabilities(profile, requiredCapabilities) {
  if (
    !Array.isArray(requiredCapabilities) ||
    requiredCapabilities.length > MAX_ACCEPTED_BACKEND_CAPABILITIES_V1 ||
    requiredCapabilities.some((capability) => !validToken(capability))
  ) {
    fail("backend_transport_invalid_request");
  }
  const normalized = [...new Set(requiredCapabilities)].sort();
  const declared = new Set(profile.expected?.capabilities);
  for (const capability of normalized) {
    if (!declared.has(capability)) {
      failBackendLacks(profile, "backend_transport_profile_capability_missing", { capability });
    }
  }
  return normalized;
}

function serializeBounded(value, maximum, code) {
  let source;
  try {
    source = JSON.stringify(value);
  } catch {
    fail(code);
  }
  if (
    typeof source !== "string" ||
    Buffer.byteLength(source, "utf8") + 1 > maximum
  ) {
    fail(code);
  }
  return Buffer.from(`${source}\n`, "utf8");
}

function validateProfile(profile) {
  if (
    !record(profile) ||
    !validToken(profile.id) ||
    !record(profile.transport) ||
    !record(profile.expected) ||
    !validToken(profile.expected.backendId) ||
    !validGeneration(profile.expected.generation) ||
    !record(profile.expected.protocol) ||
    !validProtocolVersion(profile.expected.protocol.minimum) ||
    !validProtocolVersion(profile.expected.protocol.maximum) ||
    compareVersions(
      profile.expected.protocol.minimum,
      profile.expected.protocol.maximum,
    ) > 0 ||
    !Array.isArray(profile.expected.capabilities) ||
    !Number.isSafeInteger(profile.deadlineMs) ||
    profile.deadlineMs < 1
  ) {
    fail("backend_transport_invalid_request");
  }
}

export function createBackendTransportRequest(
  profile,
  {
    body,
    operation,
    requestId = randomUUID(),
    requiredCapabilities = [],
    scopeId,
    inputOrigin,
    connection,
  },
) {
  validateProfile(profile);
  const persistent = connection !== undefined;
  if (
    !validToken(requestId) || !validToken(operation) || !record(body) ||
    !Array.isArray(requiredCapabilities) ||
    (scopeId !== undefined && !validToken(scopeId)) ||
    (inputOrigin !== undefined && (inputOrigin !== "person" || !takesPersonInputOrigin(operation, requiredCapabilities))) ||
    (persistent && (!record(connection) || Object.keys(connection).length !== 1 || connection.mode !== "persistent_v1"))
  ) {
    fail("backend_transport_invalid_request");
  }
  const withScope = scopeId === undefined || requiredCapabilities.includes("backend.scope.v1")
    ? requiredCapabilities
    : [...requiredCapabilities, "backend.scope.v1"];
  const required = normalizeRequiredCapabilities(
    profile,
    persistent && !withScope.includes("backend.connection.persistent")
      ? [...withScope, "backend.connection.persistent"]
      : withScope,
  );
  const request = {
    schemaVersion: BACKEND_TRANSPORT_SCHEMA_VERSION,
    apiVersion: BACKEND_TRANSPORT_API_VERSION,
    kind: "dure.backend.request",
    requestId,
    operation,
    ...(inputOrigin === undefined ? {} : { inputOrigin }),
    ...(persistent ? { connection: { mode: "persistent_v1" } } : {}),
    expected: {
      backendId: profile.expected.backendId,
      generation: profile.expected.generation,
      ...(scopeId === undefined ? {} : { scopeId }),
      protocol: {
        minimum: { ...profile.expected.protocol.minimum },
        maximum: { ...profile.expected.protocol.maximum },
      },
      requiredCapabilities: required,
    },
    body,
  };
  return {
    request,
    bytes: serializeBounded(
      request,
      MAX_BACKEND_TRANSPORT_REQUEST_BYTES,
      "backend_transport_invalid_request",
    ),
    requiredCapabilities: required,
  };
}

function decodeResponse(value, maximumBytes) {
  const bytes = Buffer.isBuffer(value) ? value : Buffer.from(value ?? "");
  if (bytes.byteLength > maximumBytes) {
    fail("backend_transport_output_limit");
  }
  let source;
  try {
    source = new TextDecoder("utf-8", { fatal: true }).decode(bytes);
  } catch {
    fail("backend_transport_malformed_response");
  }
  let response;
  try {
    response = JSON.parse(source);
  } catch {
    fail("backend_transport_malformed_response");
  }
  return response;
}

function validateBackendHandshake(
  backend,
  { nowMs, profile, requiredCapabilities },
) {
  assertRecord(backend);
  assertOnlyKeys(
    backend,
    new Set([
      "id",
      "generation",
      "protocol",
      "capabilities",
      "observedAtMs",
    ]),
  );
  if (!validToken(backend.id) || !validGeneration(backend.generation)) {
    fail("backend_transport_malformed_response");
  }
  if (backend.id !== profile.expected.backendId) {
    fail("backend_transport_backend_mismatch");
  }
  if (backend.generation !== profile.expected.generation) failBackendReplaced(profile);
  if (!validProtocolVersion(backend.protocol)) {
    fail("backend_transport_malformed_response");
  }
  if (
    compareVersions(backend.protocol, profile.expected.protocol.minimum) < 0 ||
    compareVersions(backend.protocol, profile.expected.protocol.maximum) > 0
  ) {
    fail("backend_transport_protocol_incompatible");
  }
  const capabilities = parseCapabilities(backend.capabilities);
  const capabilitySet = new Set(capabilities);
  for (const capability of [
    ...profile.expected.capabilities,
    ...requiredCapabilities,
  ]) {
    if (!capabilitySet.has(capability)) {
      failBackendLacks(profile, "backend_transport_capability_missing", { capability });
    }
  }
  if (
    !Number.isSafeInteger(backend.observedAtMs) ||
    backend.observedAtMs < 0 ||
    backend.observedAtMs > nowMs + MAX_CLOCK_SKEW_MS
  ) {
    fail("backend_transport_malformed_response");
  }
  if (nowMs - backend.observedAtMs > MAX_CLOCK_SKEW_MS) {
    fail("backend_transport_backend_stale");
  }
  return {
    id: backend.id,
    generation: backend.generation,
    protocol: { ...backend.protocol },
    capabilities,
    observedAtMs: backend.observedAtMs,
    sourceAgeMs: Math.max(0, nowMs - backend.observedAtMs),
  };
}

export function parseBackendTransportResponse(
  value,
  {
    nowMs = Date.now(),
    profile,
    requestId,
    readProviderRefusal,
    requiredCapabilities = [],
    maxResponseBytes = MAX_BACKEND_TRANSPORT_RESPONSE_BYTES,
  },
) {
  validateProfile(profile);
  if (
    !validToken(requestId) ||
    !Number.isSafeInteger(nowMs) ||
    nowMs < 0 ||
    !Number.isSafeInteger(maxResponseBytes) ||
    maxResponseBytes < 1 ||
    maxResponseBytes > MAX_BACKEND_TRANSPORT_LARGE_RESPONSE_BYTES
  ) {
    fail("backend_transport_invalid_request");
  }
  const response = decodeResponse(value, maxResponseBytes);
  assertRecord(response);
  assertOnlyKeys(
    response,
    new Set([
      "schemaVersion",
      "apiVersion",
      "kind",
      "requestId",
      "backend",
      "result",
      "error",
    ]),
  );
  if (
    response.schemaVersion !== BACKEND_TRANSPORT_SCHEMA_VERSION ||
    response.apiVersion !== BACKEND_TRANSPORT_API_VERSION ||
    !new Set(["dure.backend.response", "dure.backend.error"]).has(
      response.kind,
    ) ||
    response.requestId !== requestId
  ) {
    fail("backend_transport_malformed_response");
  }
  const backend = validateBackendHandshake(response.backend, {
    nowMs,
    profile,
    requiredCapabilities,
  });
  if (response.kind === "dure.backend.error") {
    if (response.result !== undefined) {
      fail("backend_transport_malformed_response");
    }
    assertRecord(response.error);
    assertOnlyKeys(response.error, new Set(["code", "message", "details"]));
    if (
      !validToken(response.error.code) ||
      !validMessage(response.error.message)
    ) {
      fail("backend_transport_malformed_response");
    }
    if (
      response.error.details !== undefined &&
      !record(response.error.details)
    ) {
      fail("backend_transport_malformed_response");
    }
    const disposition = response.error.details?.disposition;
    if (disposition !== undefined && !validOperationDisposition(disposition)) {
      fail("backend_transport_malformed_response");
    }
    const details = remoteRefusalDetails(profile, response.error, readProviderRefusal);
    if (details.code === "backend_operation_unsupported") {
      failBackendLacks(profile, "backend_transport_remote_error", details);
    }
    fail("backend_transport_remote_error", { details });
  }
  if (response.error !== undefined || response.result === undefined) {
    fail("backend_transport_malformed_response");
  }
  return {
    schemaVersion: BACKEND_TRANSPORT_SCHEMA_VERSION,
    apiVersion: BACKEND_TRANSPORT_API_VERSION,
    kind: "dure.backend.result",
    requestId,
    backend,
    result: response.result,
  };
}

function boundedPath(value) {
  return (
    typeof value === "string" &&
    value.length > 0 &&
    value.length <= MAX_PATH_LENGTH &&
    isAbsolute(value) &&
    !/[\u0000-\u001f\u007f]/.test(value)
  );
}

function sshForwardTarget(endpoint) {
  if (endpoint.kind !== "tcp") {
    fail("backend_transport_endpoint_unsupported");
  }
  const host = endpoint.host.includes(":")
    ? `[${endpoint.host}]`
    : endpoint.host;
  return `${host}:${endpoint.port}`;
}

/** How many seconds longer `ssh` waits for a server it reaches through a
 * route than the route does itself. A route nothing comes through then ends
 * first, and says at which jump host it stopped. The app waits as much
 * longer. */
const ROUTE_REPORT_SECONDS = 1;

/** The argv that reaches `profile`'s host at the address, port and account
 * it was saved with, through `proxyCommand` where its profile follows an SSH
 * config alias (`backend-ssh-route-command.mjs`). The saved name is what its
 * pinned keys are filed under, wherever the route goes. */
function buildSshTransportArgv(
  profile,
  resolvedReferences,
  { proxyCommand, sshCommand = "ssh" } = {},
) {
  validateProfile(profile);
  if (
    profile.transport.kind !== "ssh" ||
    !validMessage(sshCommand) ||
    (proxyCommand !== undefined && typeof proxyCommand !== "string")
  ) {
    fail("backend_transport_invalid_request");
  }
  const to = savedSshDestination(profile);
  if (!isSshDestination(to)) fail("backend_transport_invalid_request");
  assertRecord(resolvedReferences, "backend_transport_reference_unavailable");
  const knownHostsFile = resolvedReferences.knownHostsFile;
  if (!boundedPath(knownHostsFile)) {
    fail("backend_transport_reference_unavailable");
  }
  const hostKeys = sshOptionPath(knownHostsFile);
  if (hostKeys === null) fail("backend_transport_reference_unavailable");
  const connectTimeout =
    Math.max(1, Math.ceil(profile.transport.connectTimeoutMs / 1_000)) +
    (proxyCommand === undefined ? 0 : ROUTE_REPORT_SECONDS);
  const argv = [
    sshCommand,
    "-F",
    "/dev/null",
    "-T",
    ...PROFILE_SSH_OPTIONS.flatMap((option) => ["-o", option]),
    "-o",
    `ConnectTimeout=${connectTimeout}`,
    "-o",
    `UserKnownHostsFile=${hostKeys}`,
  ];
  if (proxyCommand !== undefined) argv.push("-o", `ProxyCommand=${proxyCommand}`);
  if (profile.auth.kind === "identity_file") {
    if (!boundedPath(resolvedReferences.identityFile)) {
      fail("backend_transport_reference_unavailable");
    }
    const identityFile = sshOptionPath(resolvedReferences.identityFile);
    if (identityFile === null) fail("backend_transport_reference_unavailable");
    argv.push(
      "-o",
      "IdentitiesOnly=yes",
      "-o",
      `IdentityFile=${identityFile}`,
    );
  } else if (profile.auth.kind === "ssh_agent") {
    // With -F /dev/null, omitting IdentityFile lets ssh try its defaults after the agent.
    argv.push("-o", "IdentitiesOnly=no");
  } else {
    fail("backend_transport_invalid_request");
  }
  argv.push("-p", String(to.port), "-l", profile.transport.user);
  return { argv, host: to.host };
}

/** SSH argv that runs one fixed remote command; the caller owns its quoting.
 * `options.proxyCommand` is the route of a profile that follows an SSH config
 * alias (`exchangeOverSshProfile`). */
export function buildSshCommandArgv(
  profile,
  resolvedReferences,
  command,
  options = {},
) {
  if (
    typeof command !== "string" ||
    command.length === 0 ||
    command.length > MAX_REMOTE_COMMAND_LENGTH ||
    /[\u0000-\u001f\u007f]/.test(command)
  ) {
    fail("backend_transport_invalid_request");
  }
  const { argv, host } = buildSshTransportArgv(profile, resolvedReferences, options);
  return [...argv, "--", host, command];
}

/** The remote command that runs a POSIX shell script sent on stdin. */
export const SSH_STDIN_SHELL = "/bin/sh -s";

export function buildSshStdinShellArgv(
  profile,
  resolvedReferences,
  options = {},
) {
  return buildSshCommandArgv(profile, resolvedReferences, SSH_STDIN_SHELL, options);
}

export function buildBackendSshArgv(
  profile,
  resolvedReferences,
  options = {},
) {
  const { argv, host } = buildSshTransportArgv(profile, resolvedReferences, options);
  if (profile.transport.endpoint.kind === "tcp") {
    argv.push(
      "-W",
      sshForwardTarget(profile.transport.endpoint),
      "--",
      host,
    );
  } else if (profile.transport.endpoint.kind === "unix_socket") {
    if (!profile.expected.capabilities.includes(SSH_GATEWAY_CAPABILITY)) {
      failBackendLacks(profile, "backend_transport_profile_capability_missing", {
        capability: SSH_GATEWAY_CAPABILITY,
      });
    }
    argv.push("--", host, DURE_CONTROL_PLANE_GATEWAY,
      ...gatewayArguments(profile.transport.endpoint.path, profile.expected.generation));
  } else {
    fail("backend_transport_endpoint_unsupported");
  }
  return argv;
}

export async function exchangeLocalBackendRequest(endpoint, input, {
  connect, clearResponse = false, deadlineMs, lstat, platform = process.platform,
  maxResponseBytes = MAX_BACKEND_TRANSPORT_RESPONSE_BYTES, signal, generation,
  environment = process.env, spawnProcess, onStdout,
}) {
  const unavailable = { kind: "unavailable", stdout: Buffer.alloc(0) };
  if (!record(endpoint) || !localEndpointSupported(endpoint, platform) || !Buffer.isBuffer(input) ||
      !Number.isSafeInteger(deadlineMs) || deadlineMs < 1) return unavailable;
  if (signal?.aborted) return { kind: "aborted", stdout: Buffer.alloc(0) };
  if (platform === "win32") {
    // Only the native gateway can verify the pipe owner and restrict impersonation.
    const program = controlPlaneProgram(environment, platform);
    if (!program || !validGeneration(generation)) return unavailable;
    const argv = [program, ...gatewayArguments(endpoint.name, generation)];
    return exchangeCommandStdio(argv, input, {
      deadlineMs, maxResponseBytes, signal, environment, spawnProcess, onStdout, clearResponse,
    });
  }
  return new Promise((resolve) => {
    let socket;
    let settled = false;
    const finish = (kind) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      signal?.removeEventListener("abort", onAbort);
      socket?.destroy();
      resolve({ kind, stdout: reply.finish(kind) });
    };
    const reply = localReply(maxResponseBytes, clearResponse, () => finish("output_limit"));
    const onAbort = () => finish("aborted");
    const timer = setTimeout(() => finish("timeout"), deadlineMs);
    signal?.addEventListener("abort", onAbort, { once: true });
    try {
      socket = reply.open(endpoint.path, connect);
      socket.on("connect", () => {
        if (!ownerOnlySocket(endpoint.path, lstat)) return finish("peer_untrusted");
        if (!settled) socket.write(input);
      });
      socket.on("end", () => finish("success"));
      socket.on("error", () => finish("unavailable"));
    } catch {
      finish("unavailable");
    }
  });
}

export function exchangeSshBackendRequest(
  argv,
  input,
  {
    deadlineMs,
    maxResponseBytes = MAX_BACKEND_TRANSPORT_RESPONSE_BYTES,
    signal,
    onStdout,
    spawnProcess,
  },
) {
  if (
    !Array.isArray(argv) || !validMessage(argv[0]) ||
    !(Buffer.isBuffer(input) || isReadable(input)) ||
    !Number.isSafeInteger(deadlineMs) || deadlineMs < 1
  ) {
    return Promise.resolve({ kind: "unavailable", stdout: Buffer.alloc(0) });
  }
  return exchangeCommandStdio(argv, input, {
    deadlineMs, maxResponseBytes, signal, onStdout, spawnProcess,
  });
}

/** Throws the transport error for a failed exchange over an SSH profile. */
export function failSshExchange(result) {
  mapExchangeFailure(result ?? { kind: "unavailable" }, "ssh");
}

function mapExchangeFailure(result, transportKind) {
  if (result.kind === "timeout") fail("backend_transport_timeout");
  if (result.kind === "aborted") fail("backend_transport_aborted");
  if (result.kind === "output_limit") fail("backend_transport_output_limit");
  if (result.kind === "peer_untrusted") {
    fail("backend_transport_peer_untrusted");
  }
  if (transportKind === "ssh") {
    if (result.kind === "unavailable") fail("backend_transport_ssh_unavailable");
    fail("backend_transport_ssh_failed", { details: sshFailureDetails(result) });
  }
  if (result.code === GATEWAY_OTHER_RIGHTS_STATUS) fail("backend_transport_other_rights");
  fail("backend_transport_unavailable");
}

/** How long a client waits for an operation that the backend answers within
 * its workflow deadline of 180 seconds (`WORKFLOW_REQUEST_DEADLINE`), such as
 * one that changes an Agent's runtime. That one first waits for the Agent's
 * lock, which an attach to a running provider may hold for 90 seconds. A
 * client that gives up sooner reports an outcome as unknown that the backend
 * is still working on. */
export const BACKEND_WORKFLOW_DEADLINE_MS = 185_000;

export async function performBackendProfileRequest(
  profile,
  requestOptions,
  {
    deadlineMs: requestedDeadlineMs,
    localExchange = exchangeLocalBackendRequest,
    readProviderRefusal,
    platform = process.platform, environment, spawnProcess, onStdout,
    clearResponse = false,
    maxResponseBytes = MAX_BACKEND_TRANSPORT_RESPONSE_BYTES,
    now = Date.now,
    resolveSshReferences,
    signal,
    sshCommand,
    sshExchange = exchangeSshBackendRequest,
    hmuxCommand,
  } = {},
) {
  let effectiveRequestOptions = requestOptions;
  if (
    profile?.transport?.kind === "ssh" &&
    profile.transport.endpoint?.kind === "unix_socket"
  ) {
    const requestedCapabilities = requestOptions?.requiredCapabilities ?? [];
    if (!Array.isArray(requestedCapabilities)) {
      fail("backend_transport_invalid_request");
    }
    effectiveRequestOptions = {
      ...requestOptions,
      requiredCapabilities: [
        ...requestedCapabilities,
        SSH_GATEWAY_CAPABILITY,
      ],
    };
  }
  const { bytes, request, requiredCapabilities } =
    createBackendTransportRequest(profile, effectiveRequestOptions);
  const deadlineMs = Math.min(
    profile.deadlineMs,
    requestedDeadlineMs ?? profile.deadlineMs,
  );
  if (!Number.isSafeInteger(deadlineMs) || deadlineMs < 1) {
    fail("backend_transport_invalid_request");
  }
  if (
    !Number.isSafeInteger(maxResponseBytes) ||
    maxResponseBytes < 1 ||
    maxResponseBytes > MAX_BACKEND_TRANSPORT_LARGE_RESPONSE_BYTES
  ) {
    fail("backend_transport_invalid_request");
  }
  let exchange;
  if (profile.transport.kind === "local") {
    exchange = await localExchange(profile.transport.endpoint, bytes, {
      ...(platform === "win32" && { platform, generation: profile.expected.generation, environment, spawnProcess, onStdout }),
      clearResponse,
      deadlineMs,
      maxResponseBytes,
      signal,
    });
  } else if (profile.transport.kind === "ssh") {
    if (typeof resolveSshReferences !== "function") {
      fail("backend_transport_reference_unavailable");
    }
    let references;
    try {
      references = resolveSshReferences(sshProfileReferences(profile));
    } catch (error) {
      // A profile that pins no host key says so, with the way to pin one
      // again (#2232); any other failure to read its material stays opaque.
      if (error?.code === "backend_transport_host_key_not_pinned" || saysWhatToDo(error)) throw error;
      fail("backend_transport_reference_unavailable");
    }
    exchange = await exchangeOverSshProfile(
      profile,
      references,
      (material, options) => buildBackendSshArgv(profile, material, options),
      bytes,
      { deadlineMs, maxResponseBytes, signal, sshCommand, sshExchange, hmuxCommand },
    );
  } else {
    fail("backend_transport_endpoint_unsupported");
  }
  // SSH can lose the remote exit status after delivering the whole answer.
  // Only a validated result or refusal settles the request in that case.
  const lostStatus = profile.transport.kind === "ssh" && exchange?.kind === "nonzero" &&
    exchange.code === 255 && exchange.stdout?.length > 0;
  try {
    if (exchange?.kind !== "success" && !lostStatus) {
      if (gatewayFoundReplacement(profile, exchange)) failBackendReplaced(profile);
      // A partial reply must not trigger recovery for an absent endpoint.
      if (profile.transport.kind === "local" && exchange?.kind === "nonzero" && exchange.stdout?.length) {
        fail("backend_transport_malformed_response");
      }
      mapExchangeFailure(
        exchange ?? { kind: "unavailable" },
        profile.transport.kind,
      );
    }
    return parseBackendTransportResponse(exchange.stdout, {
      nowMs: now(),
      profile,
      requestId: request.requestId,
      readProviderRefusal,
      requiredCapabilities,
      maxResponseBytes,
    });
  } catch (error) {
    if (lostStatus && error.code !== "backend_transport_remote_error") {
      mapExchangeFailure(exchange, "ssh");
    }
    throw error;
  } finally {
    if (clearResponse && Buffer.isBuffer(exchange?.stdout)) exchange.stdout.fill(0);
  }
}

export function backendTransportErrorReport(error, profile) {
  const typed =
    error instanceof BackendTransportError
      ? error
      : new BackendTransportError("backend_transport_unavailable");
  return {
    schemaVersion: BACKEND_TRANSPORT_SCHEMA_VERSION,
    apiVersion: BACKEND_TRANSPORT_API_VERSION,
    kind: "dure.backend.transport_error",
    profile: record(profile)
      ? { id: profile.id, transport: profile.transport?.kind }
      : null,
    error: {
      code: typed.code,
      message: typed.details?.remoteMessage ?? typed.message,
      ...(typed.details?.capability
        ? { capability: typed.details.capability }
        : {}),
      ...(typed.details?.code ? { remoteCode: typed.details.code } : {}),
      ...(validToken(typed.details?.reasonCode)
        ? { reasonCode: typed.details.reasonCode }
        : {}),
      ...(validToken(typed.details?.reasonCheck)
        ? { reasonCheck: typed.details.reasonCheck }
        : {}),
      ...(isDureDomainIdV1(typed.details?.accountId)
        ? { accountId: typed.details.accountId }
        : {}),
      ...(isDureDomainIdV1(typed.details?.alternative)
        ? { alternative: typed.details.alternative }
        : {}),
      ...(validToken(typed.details?.reasonLogin)
        ? { reasonLogin: typed.details.reasonLogin }
        : {}),
      ...(validToken(typed.details?.keptCause)
        ? { keptCause: typed.details.keptCause }
        : {}),
      ...(validToken(typed.details?.pendingCheck)
        ? { pendingCheck: typed.details.pendingCheck }
        : {}),
      ...moveBackgroundDetails(typed.details),
      ...(validToken(typed.details?.providerCode)
        ? { providerCode: typed.details.providerCode }
        : {}),
      ...(typed.details?.jumpHost ? { jumpHost: typed.details.jumpHost } : {}),
      ...(typed.details?.otherAccount ? { otherAccount: typed.details.otherAccount } : {}),
      ...integrationRefusalDetails(typed.details),
      ...environmentRecipeRefusalDetails(typed.details),
      ...(validOperationDisposition(typed.details?.disposition)
        ? { disposition: typed.details.disposition }
        : {}),
      ...(typed.details?.backgroundWork
        ? { backgroundWork: typed.details.backgroundWork }
        : {}),
      ...(typed.details?.logins ? { logins: typed.details.logins } : {}),
      ...(typed.details?.nextRoomAtMs ? { nextRoomAtMs: typed.details.nextRoomAtMs } : {}),
      ...(typed.details?.limitResetsAtMs !== undefined
        ? { limitResetsAtMs: typed.details.limitResetsAtMs }
        : {}),
      ...(validToken(typed.details?.queueId) ? { queueId: typed.details.queueId } : {}),
      ...(typed.details?.waitReason ? { waitReason: typed.details.waitReason } : {}),
    },
  };
}
