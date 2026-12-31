import { address, gatewayEnvironment, localEndpoint, windows } from "./lib/dure-cli-local-backend-fixture.mjs";
import { EventEmitter } from "node:events";
import { createConnection, createServer } from "node:net";
import { chmodSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import { resolveBackendSshReferencesFromEnvironment } from "../cli/lib/backend-ssh-references.mjs";
import {
  MAX_ACCEPTED_BACKEND_CAPABILITIES_V1,
  MAX_ADVERTISED_BACKEND_CAPABILITIES_V1,
} from "../cli/lib/backend-capabilities.mjs";
import { parseBackendProfiles } from "../cli/lib/backend-profiles.mjs";
import { CONTROL_PLANE_CAPABILITIES } from "../cli/lib/control-plane-contract.mjs";
import {
  BACKEND_TRANSPORT_API_VERSION,
  MAX_BACKEND_TRANSPORT_REQUEST_BYTES,
  MAX_BACKEND_TRANSPORT_RESPONSE_BYTES,
  BackendTransportError,
  backendTransportErrorReport,
  buildBackendSshArgv,
  createBackendTransportRequest,
  exchangeLocalBackendRequest,
  exchangeSshBackendRequest,
  parseBackendTransportResponse,
  performBackendProfileRequest,
} from "../cli/lib/backend-transport.mjs";
import {
  identityFileAuth,
  sshBackendProfile,
} from "./lib/dure-cli-ssh-fixture.mjs";

const modulePath = fileURLToPath(
  new URL("../cli/lib/backend-transport.mjs", import.meta.url),
);
// The fixed options the app's backend client (crates/dure-app/backend-client
// ssh.rs) passes as well.
const sharedSshOptions = JSON.parse(
  readFileSync(
    fileURLToPath(
      new URL(
        "../crates/dure-app/backend-client/testdata/profile-ssh-options.json",
        import.meta.url,
      ),
    ),
    "utf8",
  ),
).options;
const temporaryRoots = [];

describe("backend capability contract", () => {
  // Readers accept more than any build advertises, so a later build may
  // advertise more without locking this client out.
  const capabilities = (length) =>
    Array.from({ length }, (_, index) => `capability.${index}`);
  const maximum = capabilities(MAX_ACCEPTED_BACKEND_CAPABILITIES_V1);
  const pastAdvertised = capabilities(MAX_ADVERTISED_BACKEND_CAPABILITIES_V1 + 1);

  it.each([
    ["current backend", CONTROL_PLANE_CAPABILITIES],
    ["list one past the advertised limit", pastAdvertised],
    ["accepted maximum", maximum],
  ])("accepts the %s in profiles, requests and handshakes", (_name, capabilities) => {
    const profile = localProfile();
    profile.expected.capabilities = [...capabilities];
    const source = JSON.stringify({
      schemaVersion: 1,
      kind: "dure.backend_profiles",
      profiles: [profile],
    });
    const selected = parseBackendProfiles(source).profiles[0];
    const request = createBackendTransportRequest(selected, {
      body: { schemaVersion: 1 },
      operation: "backend.ping",
      requiredCapabilities: capabilities,
    });
    const response = parseBackendTransportResponse(
      responseBytes(selected, request.request.requestId),
      {
        profile: selected,
        requestId: request.request.requestId,
        requiredCapabilities: request.requiredCapabilities,
        nowMs: 1_000,
      },
    );
    expect(response.backend.capabilities).toEqual([...capabilities].sort());
  });

  it.each([
    ["over maximum", [...maximum, "capability.extra"]],
    ["duplicate", [...maximum.slice(1), maximum[1]]],
    ["invalid token", [...maximum.slice(1), "invalid capability"]],
  ])("rejects %s in profiles and handshakes", (_name, capabilities) => {
    const profile = localProfile();
    const invalid = structuredClone(profile);
    invalid.expected.capabilities = capabilities;
    expect(() => parseBackendProfiles(JSON.stringify({
      schemaVersion: 1,
      kind: "dure.backend_profiles",
      profiles: [invalid],
    }))).toThrow();
    expect(() => parseBackendTransportResponse(
      responseBytes(profile, "capability-bound", { backend: { capabilities } }),
      { profile, requestId: "capability-bound", nowMs: 1_000 },
    )).toThrow("the backend response is malformed");
  });
});

afterEach(() => {
  for (const root of temporaryRoots.splice(0)) {
    rmSync(root, { force: true, recursive: true });
  }
});

function temporaryRoot() {
  const root = mkdtempSync(join(tmpdir(), "dure-backend-transport-"));
  temporaryRoots.push(root);
  return root;
}

function sshReferences(profile) {
  const root = temporaryRoot();
  const identity = join(root, "identity");
  const knownHosts = join(root, "known-hosts");
  writeFileSync(identity, "fixture-only-identity", { mode: 0o600 });
  writeFileSync(knownHosts, "fixture-only-known-hosts", { mode: 0o600 });
  // Windows refuses SSH credentials. These exchanges supply their own
  // transport, so give the argv builder the fixture paths directly there.
  if (windows) return { pin: () => ({ identityFile: identity, knownHostsFile: knownHosts, dispose() {} }) };
  return resolveBackendSshReferencesFromEnvironment({
    auth: profile.auth, trust: profile.trust, profileId: profile.id,
  }, {
    DURE_HOME: root,
    DURE_BACKEND_SSH_REFERENCE_PROFILE: profile.id,
    DURE_BACKEND_IDENTITY_FILE: identity,
    DURE_BACKEND_KNOWN_HOSTS_FILE: knownHosts,
  });
}

function localProfile(overrides = {}) {
  const root = temporaryRoot();
  const raw = {
    id: "local-primary",
    default: true,
    transport: {
      kind: "local",
      endpoint: localEndpoint(join(root, "backend.sock")),
    },
    auth: { kind: "peer" },
    trust: { kind: "local_peer" },
    expected: {
      backendId: "local-backend",
      generation: "generation-local-1",
      protocol: {
        minimum: { major: 1, minor: 0 },
        maximum: { major: 1, minor: 3 },
      },
      capabilities: ["agent_runtime.inspect", "agent_runtime.stop"],
    },
    // On Windows a second program carries the request, and its start alone
    // takes most of a second on a busy machine.
    deadlineMs: windows ? 10_000 : 1_000,
    ...overrides,
  };
  return parseBackendProfiles(
    JSON.stringify({
      schemaVersion: 1,
      kind: "dure.backend_profiles",
      profiles: [raw],
    }),
  ).profiles[0];
}

function remoteProfile(overrides = {}) {
  const raw = {
    ...sshBackendProfile({
      defaultProfile: true,
      host: "build.example.test",
      user: "dure_runner",
      endpointPort: 4681,
      connectTimeoutMs: 750,
      auth: identityFileAuth("remote-build"),
      generation: "generation-remote-7",
      protocol: {
        minimum: { major: 1, minor: 0 },
        maximum: { major: 1, minor: 2 },
      },
      capabilities: ["agent_runtime.inspect", "agent_runtime.stop"],
      deadlineMs: 2_000,
    }),
    ...overrides,
  };
  return parseBackendProfiles(
    JSON.stringify({
      schemaVersion: 1,
      kind: "dure.backend_profiles",
      profiles: [raw],
    }),
  ).profiles[0];
}

/** An SSH profile that reaches its backend through the host's gateway, as
 * `dure profiles add` writes them. */
function gatewayProfile() {
  return remoteProfile({
    transport: {
      kind: "ssh",
      host: "build.example.test",
      port: 22,
      user: "dure_runner",
      endpoint: {
        kind: "unix_socket",
        path: "/srv/dure/backend/control-plane.sock",
      },
      batchMode: true,
      strictHostKeyChecking: "yes",
      connectTimeoutMs: 750,
    },
    expected: {
      backendId: "remote-backend",
      generation: "generation-remote-7",
      protocol: {
        minimum: { major: 1, minor: 0 },
        maximum: { major: 1, minor: 2 },
      },
      capabilities: [
        "agent_runtime.inspect",
        "agent_runtime.stop",
        "backend.transport.ssh_gateway",
      ],
    },
  });
}

/** The status the gateway exits with when the pinned backend was replaced. */
const GATEWAY_BACKEND_REPLACED_STATUS = JSON.parse(
  readFileSync(new URL("../cli/lib/backend-gateway-replaced-status.json", import.meta.url), "utf8"),
);

function responseFor(profile, requestId, overrides = {}) {
  const backendOverrides = overrides.backend ?? {};
  return {
    schemaVersion: 1,
    apiVersion: BACKEND_TRANSPORT_API_VERSION,
    kind: "dure.backend.response",
    requestId,
    backend: {
      id: profile.expected.backendId,
      generation: profile.expected.generation,
      protocol: { major: 1, minor: 1 },
      capabilities: [...profile.expected.capabilities],
      observedAtMs: 900,
      ...backendOverrides,
    },
    result: { checkpoint: "랜딩 중", revision: 7 },
    ...Object.fromEntries(
      Object.entries(overrides).filter(([key]) => key !== "backend"),
    ),
  };
}

function responseBytes(profile, requestId, overrides) {
  return Buffer.from(
    `${JSON.stringify(responseFor(profile, requestId, overrides))}\n`,
    "utf8",
  );
}

async function expectErrorCode(operation, code) {
  try {
    await operation();
  } catch (error) {
    expect(error).toBeInstanceOf(BackendTransportError);
    expect(error.code).toBe(code);
    return error;
  }
  throw new Error(`expected ${code}`);
}

async function listen(server, socketPath) {
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(socketPath, resolve);
  });
}

async function closeServer(server) {
  await new Promise((resolve) => server.close(resolve));
}

describe("Dure backend profile transport", () => {
  const localOptions = () => ({
    now: () => 1_000,
    ...(windows && { environment: { ...process.env, ...gatewayEnvironment(temporaryRoot()) } }),
  });

  it("carries the saved data scope on the actual local request", async () => {
    const profile = localProfile();
    profile.expected.capabilities.push("backend.scope.v1");
    let observedRequest;
    const server = createServer((socket) => {
      let source = "";
      socket.on("data", (chunk) => {
        source += chunk.toString("utf8");
        if (!source.includes("\n")) return;
        observedRequest = JSON.parse(source.trim());
        socket.end(responseBytes(profile, observedRequest.requestId));
      });
    });
    await listen(server, address(profile));
    if (!windows) chmodSync(address(profile), 0o600);
    try {
      await performBackendProfileRequest(profile, {
        operation: "agent_runtime.stop", body: { agentId: "agent-1" },
        requiredCapabilities: ["agent_runtime.stop"], scopeId: "backend-scope-original",
      }, localOptions());
      expect(observedRequest.expected).toMatchObject({
        scopeId: "backend-scope-original",
        requiredCapabilities: ["agent_runtime.stop", "backend.scope.v1"],
      });
    } finally {
      await closeServer(server);
    }
  });

  it("requires receiver support for a saved scope and keeps malformed options typed", async () => {
    const profile = localProfile();
    const options = { operation: "agent_runtime.stop", body: {}, scopeId: "backend-scope-original" };
    await expectErrorCode(() => createBackendTransportRequest(profile, options), "backend_transport_profile_capability_missing");
    profile.expected.capabilities.push("backend.scope.v1");
    await expectErrorCode(() => createBackendTransportRequest(profile, { ...options, requiredCapabilities: null }), "backend_transport_invalid_request");
    await expectErrorCode(() => createBackendTransportRequest(profile, { ...options, scopeId: "invalid scope" }), "backend_transport_invalid_request");
  });

  it("exchanges one bounded request over a local socket without app state", async () => {
    const profile = localProfile();
    const socketPath = address(profile);
    let observedRequest;
    const server = createServer((socket) => {
      let source = "";
      socket.on("data", (chunk) => {
        source += chunk.toString("utf8");
        if (!source.includes("\n")) return;
        observedRequest = JSON.parse(source.trim());
        socket.end(responseBytes(profile, observedRequest.requestId));
      });
    });
    await listen(server, socketPath);
    if (!windows) chmodSync(socketPath, 0o600);

    try {
      const result = await performBackendProfileRequest(
        profile,
        {
          body: {
            identity: {
              agentId: "agent-1",
              sessionId: "session-1",
              bindingGeneration: 3,
            },
          },
          operation: "agent_runtime.inspect",
          requestId: "request-local-1",
          requiredCapabilities: ["agent_runtime.inspect"],
        },
        localOptions(),
      );

      expect(observedRequest).toMatchObject({
        schemaVersion: 1,
        apiVersion: BACKEND_TRANSPORT_API_VERSION,
        kind: "dure.backend.request",
        requestId: "request-local-1",
        operation: "agent_runtime.inspect",
        expected: {
          backendId: "local-backend",
          generation: "generation-local-1",
          requiredCapabilities: ["agent_runtime.inspect"],
        },
      });
      expect(result).toMatchObject({
        kind: "dure.backend.result",
        backend: {
          id: "local-backend",
          generation: "generation-local-1",
          sourceAgeMs: 100,
        },
        result: { checkpoint: "랜딩 중", revision: 7 },
      });
      expect(readFileSync(modulePath, "utf8")).not.toMatch(
        /(?:server\.json|agents\.json)/,
      );
    } finally {
      await closeServer(server);
    }
  });

  it("reads a bounded reply directly into the buffer cleared after parsing", async () => {
    const profile = localProfile();
    const path = address(profile);
    const frame = responseBytes(profile, "one");
    const server = createServer((socket) => socket.once("data", () => socket.end(frame)));
    await listen(server, path);
    if (!windows) chmodSync(path, 0o600);
    let received;
    try {
      const reply = await performBackendProfileRequest(profile, {
        operation: "team.personal_secret", body: {}, requestId: "one",
      }, {
        ...localOptions(), clearResponse: true, maxResponseBytes: frame.length,
        localExchange: async (endpoint, input, options) => {
          let target;
          const chunks = [];
          const result = await exchangeLocalBackendRequest(endpoint, input, {
            ...options,
            onStdout: (chunk) => chunks.push(chunk),
            connect: (args) => {
              target = args.onread.buffer();
              return createConnection(args);
            },
          });
          received = result.stdout;
          expect(received.equals(frame)).toBe(true);
          if (windows) {
            expect(chunks.length).toBeGreaterThan(0);
            expect(chunks.every((chunk) => chunk.every((byte) => byte === 0))).toBe(true);
          } else {
            expect(received.buffer).toBe(target.buffer);
          }
          return result;
        },
      });
      expect(reply.result.revision).toBe(7);
      expect(received.every((byte) => byte === 0)).toBe(true);
    } finally {
      await closeServer(server);
    }
  });

  it.each(["refused", "malformed"])("clears just the received slice for a %s reply", async (kind) => {
    const profile = localProfile();
    const frame = kind === "malformed" ? Buffer.from("{") : responseBytes(profile, "one", {
      kind: "dure.backend.error", result: undefined, error: { code: "team_refused", message: "Refused" },
    });
    const pool = Buffer.concat([Buffer.of(1), frame, Buffer.of(2)]);
    const stdout = pool.subarray(1, -1);
    await expectErrorCode(() => performBackendProfileRequest(profile, {
      operation: "team.personal_secret", body: {}, requestId: "one",
    }, {
      clearResponse: true, now: () => 1_000, localExchange: async () => ({ kind: "success", stdout }),
    }), kind === "malformed" ? "backend_transport_malformed_response" : "backend_transport_remote_error");
    expect(stdout.every((byte) => byte === 0)).toBe(true);
    expect([pool[0], pool.at(-1)]).toEqual([1, 2]);
  });

  it.each(["timeout", "aborted", "output_limit", "unavailable"])("clears a partial read on %s", async (kind) => {
    const controller = new AbortController();
    let received;
    let remaining;
    const answer = await exchangeLocalBackendRequest(
      { kind: "unix_socket", path: "/unused" }, Buffer.alloc(0), {
        platform: "linux", clearResponse: true, maxResponseBytes: 4, signal: controller.signal, deadlineMs: 50,
        connect: ({ onread }) => {
          const socket = new EventEmitter();
          socket.destroy = () => {};
          queueMicrotask(() => {
            received = onread.buffer();
            received.fill(1, 0, 2);
            onread.callback(2, received);
            const rest = onread.buffer();
            remaining = rest.length;
            if (kind === "output_limit") onread.callback(rest.fill(1).length, rest);
            if (kind === "aborted") controller.abort();
            if (kind === "unavailable") socket.emit("error");
          });
          return socket;
        },
      },
    );
    expect(answer.kind).toBe(kind);
    expect(remaining).toBe(3);
    expect(received.every((byte) => byte === 0)).toBe(true);
  });

  it.skipIf(windows)("refuses a local socket owned by another OS user before writing (Unix uid)", async () => {
    const socket = new EventEmitter();
    let destroyed = false;
    let written = false;
    socket.destroy = () => {
      destroyed = true;
    };
    socket.write = () => {
      written = true;
    };
    const result = await exchangeLocalBackendRequest(
      { kind: "unix_socket", path: "/tmp/foreign-backend.sock" },
      Buffer.from("{}\n"),
      {
        connect: () => {
          queueMicrotask(() => socket.emit("connect"));
          return socket;
        },
        deadlineMs: 1_000,
        lstat: () => ({
          isSocket: () => true,
          isSymbolicLink: () => false,
          mode: 0o140600,
          uid: (process.geteuid?.() ?? 0) + 1,
        }),
      },
    );

    expect(result).toEqual({
      kind: "peer_untrusted",
      stdout: Buffer.alloc(0),
    });
    expect(destroyed).toBe(true);
    expect(written).toBe(false);
  });

  it.skipIf(windows)("refuses a group-accessible local socket before writing request bytes (Unix mode bits)", async () => {
    const profile = localProfile();
    const socketPath = address(profile);
    let observedBytes = 0;
    const server = createServer((socket) => {
      socket.on("data", (chunk) => {
        observedBytes += chunk.byteLength;
      });
    });
    await listen(server, socketPath);
    chmodSync(socketPath, 0o660);

    try {
      const result = await exchangeLocalBackendRequest(
        profile.transport.endpoint,
        Buffer.from("{}\n"),
        { deadlineMs: 1_000 },
      );
      expect(result.kind).toBe("peer_untrusted");
      expect(observedBytes).toBe(0);
    } finally {
      await closeServer(server);
    }
  });

  it("uses bounded non-interactive SSH stdio forwarding without reference leaks", async () => {
    const profile = remoteProfile();
    let observedArgv;
    let observedRequest;
    const result = await performBackendProfileRequest(
      profile,
      {
        body: { agentId: "agent-remote" },
        operation: "agent_runtime.inspect",
        requestId: "request-ssh-1",
        requiredCapabilities: ["agent_runtime.inspect"],
      },
      {
        now: () => 1_000,
        resolveSshReferences: ({ auth, trust }) => {
          expect(auth.reference).toBe("credential-profile:remote-build");
          expect(trust.reference).toBe("known-hosts-profile:remote-build");
          return sshReferences(profile);
        },
        sshExchange: async (argv, input) => {
          observedArgv = argv;
          observedRequest = JSON.parse(input.toString("utf8"));
          return {
            kind: "success",
            stdout: responseBytes(profile, observedRequest.requestId),
          };
        },
      },
    );

    const fixed = [
      "ssh",
      "-F",
      "/dev/null",
      "-T",
      ...sharedSshOptions.flatMap((option) => ["-o", option]),
    ];
    expect(observedArgv.slice(0, fixed.length)).toEqual(fixed);
    expect(observedArgv).toContain("127.0.0.1:4681");
    expect(observedArgv.at(-1)).toBe("build.example.test");
    expect(JSON.stringify(observedArgv)).not.toContain(
      "credential-profile:remote-build",
    );
    expect(JSON.stringify(observedArgv)).not.toContain(
      "known-hosts-profile:remote-build",
    );
    expect(observedRequest.operation).toBe("agent_runtime.inspect");
    expect(result.backend.id).toBe("remote-backend");
  });

  it("uses the fixed authenticated gateway for an SSH Unix endpoint", async () => {
    const profile = gatewayProfile();
    let argv;
    let request;
    const result = await performBackendProfileRequest(
      profile,
      {
        body: { agentId: "agent-remote" },
        operation: "agent_runtime.inspect",
        requestId: "request-ssh-gateway-1",
        requiredCapabilities: ["agent_runtime.inspect"],
      },
      {
        now: () => 1_000,
        resolveSshReferences: () => sshReferences(profile),
        sshExchange: async (observedArgv, input) => {
          argv = observedArgv;
          request = JSON.parse(input.toString("utf8"));
          return {
            kind: "success",
            stdout: responseBytes(profile, request.requestId),
          };
        },
      },
    );

    expect(argv).not.toContain("-W");
    expect(argv.slice(-7)).toEqual([
      "build.example.test",
      "~/.local/bin/dure-control-plane",
      "gateway",
      "--socket-hex",
      Buffer.from("/srv/dure/backend/control-plane.sock", "utf8").toString(
        "hex",
      ),
      "--expected-generation",
      "generation-remote-7",
    ]);
    expect(request.expected.requiredCapabilities).toEqual([
      "agent_runtime.inspect",
      "backend.transport.ssh_gateway",
    ]);
    expect(result.backend.capabilities).toContain(
      "backend.transport.ssh_gateway",
    );
  });

  it("runs an SSH stdio exchange without a shell", async () => {
    const input = Buffer.from("bounded-input\n", "utf8");
    const result = await exchangeSshBackendRequest(
      [
        process.execPath,
        "-e",
        "process.stdin.on('data', chunk => process.stdout.write(chunk))",
      ],
      input,
      { deadlineMs: 1_000 },
    );

    expect(result.kind).toBe("success");
    expect(result.stdout).toEqual(input);
  });

  it("builds a request only for capabilities declared by the selected profile", async () => {
    const profile = localProfile();
    const created = createBackendTransportRequest(profile, {
      body: { agentId: "agent-1" },
      operation: "agent_runtime.inspect",
      requestId: "request-capability-1",
      requiredCapabilities: ["agent_runtime.inspect"],
    });
    expect(created.bytes.byteLength).toBeLessThan(
      MAX_BACKEND_TRANSPORT_REQUEST_BYTES,
    );
    expect(created.requiredCapabilities).toEqual(["agent_runtime.inspect"]);

    await expectErrorCode(
      () =>
        Promise.resolve(
          createBackendTransportRequest(profile, {
            body: {},
            operation: "sessions.list",
            requestId: "request-capability-2",
            requiredCapabilities: ["sessions.list"],
          }),
        ),
      "backend_transport_profile_capability_missing",
    );
    await expectErrorCode(
      () =>
        Promise.resolve(
          createBackendTransportRequest(profile, {
            body: { checkpoint: "x".repeat(MAX_BACKEND_TRANSPORT_REQUEST_BYTES) },
            operation: "agent_runtime.stop",
            requestId: "request-too-large",
            requiredCapabilities: ["agent_runtime.stop"],
          }),
        ),
      "backend_transport_invalid_request",
    );
  });

  it.each([
    ["timeout", "backend_transport_timeout"],
    ["aborted", "backend_transport_aborted"],
    ["output_limit", "backend_transport_output_limit"],
    ["unavailable", "backend_transport_unavailable"],
  ])("maps local %s without exposing endpoint details", async (kind, code) => {
    const profile = localProfile();
    const error = await expectErrorCode(
      () =>
        performBackendProfileRequest(
          profile,
          {
            body: {},
            operation: "agent_runtime.inspect",
            requestId: `request-${kind}`,
          },
          {
            localExchange: async () => ({
              kind,
              stdout: Buffer.from(address(profile)),
            }),
          },
        ),
      code,
    );
    expect(error.message).not.toContain(address(profile));
  });

  const replaced = { kind: "nonzero", code: GATEWAY_BACKEND_REPLACED_STATUS, signal: null };
  const requestOver = (profile, exchange) =>
    performBackendProfileRequest(
      profile,
      { body: {}, operation: "agent_runtime.inspect", requestId: "request-replaced" },
      {
        resolveSshReferences: () => sshReferences(profile),
        sshExchange: async () => ({ ...exchange, stdout: Buffer.alloc(0) }),
      },
    );

  it("says the backend was replaced when the gateway on its host says so, and what to run", async () => {
    const profile = gatewayProfile();

    const error = await expectErrorCode(
      () => requestOver(profile, replaced),
      "backend_transport_generation_mismatch",
    );

    expect(error.message).toBe(
      "the backend this profile pins was replaced on its host. " +
        "Run `dure backend repin remote-build` to pin the backend running there now",
    );
  });

  it.each([
    ["any other gateway refusal", gatewayProfile, { kind: "nonzero", code: 1, signal: null }],
    ["ssh ended by a signal", gatewayProfile, { kind: "nonzero", code: null, signal: "SIGTERM" }],
    ["that status from a forwarded TCP endpoint", () => remoteProfile(), replaced],
  ])("reads %s as a failed SSH connection", async (_name, profile, exchange) => {
    await expectErrorCode(() => requestOver(profile(), exchange), "backend_transport_ssh_failed");
  });

  it.each([
    ["SSH", gatewayProfile, ". Run `dure backend repin remote-build` to pin the backend running there now"],
    ["local", localProfile, ""],
  ])("says the backend was replaced when it answers at another generation (%s profile)", async (_name, make, nextStep) => {
    const profile = make();
    const response = responseFor(profile, "request-other-generation", {
      backend: { generation: "replacement-2" },
    });

    const error = await expectErrorCode(() => Promise.resolve(
      parseBackendTransportResponse(Buffer.from(JSON.stringify(response)), {
        nowMs: 1_000, profile, requestId: "request-other-generation",
      }),
    ), "backend_transport_generation_mismatch");

    expect(error.message).toBe(`the backend this profile pins was replaced on its host${nextStep}`);
  });

  it.each([
    ["unavailable", "backend_transport_ssh_unavailable"],
    ["nonzero", "backend_transport_ssh_failed"],
  ])("maps SSH %s to a stable typed failure", async (kind, code) => {
    const profile = remoteProfile();
    await expectErrorCode(
      () =>
        performBackendProfileRequest(
          profile,
          {
            body: {},
            operation: "agent_runtime.inspect",
            requestId: `request-ssh-${kind}`,
          },
          {
            resolveSshReferences: () => sshReferences(profile),
            sshExchange: async () => ({ kind, stdout: Buffer.alloc(0) }),
          },
        ),
      code,
    );
  });

  it.each([
    [
      "backend identity",
      (response) => (response.backend.id = "other-backend"),
      "backend_transport_backend_mismatch",
    ],
    [
      "backend generation",
      (response) => (response.backend.generation = "replacement-2"),
      "backend_transport_generation_mismatch",
    ],
    [
      "protocol range",
      (response) => (response.backend.protocol = { major: 2, minor: 0 }),
      "backend_transport_protocol_incompatible",
    ],
    [
      "required capability",
      (response) => (response.backend.capabilities = ["agent_runtime.inspect"]),
      "backend_transport_capability_missing",
    ],
    [
      "request identity",
      (response) => (response.requestId = "other-request"),
      "backend_transport_malformed_response",
    ],
    [
      "unknown field",
      (response) => (response.secret = "forbidden"),
      "backend_transport_malformed_response",
    ],
    [
      "stale handshake",
      (response) => (response.backend.observedAtMs = 0),
      "backend_transport_backend_stale",
    ],
  ])("fails closed on mismatched %s", async (_name, mutate, code) => {
    const profile = localProfile();
    const response = responseFor(profile, "request-response-1");
    mutate(response);
    await expectErrorCode(
      () =>
        Promise.resolve(
          parseBackendTransportResponse(Buffer.from(JSON.stringify(response)), {
            nowMs: _name === "stale handshake" ? 120_000 : 1_000,
            profile,
            requestId: "request-response-1",
            requiredCapabilities: ["agent_runtime.inspect"],
          }),
        ),
      code,
    );
  });

  it("names the capability a refusal is about in its text, as its report does", async () => {
    const profile = localProfile();
    const response = responseFor(profile, "request-capability-named", {
      backend: { capabilities: ["agent_runtime.inspect"] },
    });
    const missing = await expectErrorCode(() => Promise.resolve(
      parseBackendTransportResponse(Buffer.from(JSON.stringify(response)), {
        nowMs: 1_000, profile, requestId: "request-capability-named",
      }),
    ), "backend_transport_capability_missing");
    expect(missing.message).toBe(
      "the backend does not provide a required capability (agent_runtime.stop)",
    );
    expect(backendTransportErrorReport(missing, profile).error).toEqual({
      code: "backend_transport_capability_missing",
      message: missing.message,
      capability: "agent_runtime.stop",
    });

    const undeclared = await expectErrorCode(() => Promise.resolve(
      createBackendTransportRequest(profile, {
        body: {}, operation: "sessions.list", requiredCapabilities: ["sessions.list"],
      }),
    ), "backend_transport_profile_capability_missing");
    expect(undeclared.message).toBe(
      "the selected backend profile does not declare a required capability (sessions.list)",
    );

    // Only a capability token is ever named.
    expect(new BackendTransportError("backend_transport_capability_missing", {
      details: { capability: "private /Users/name/path" },
    }).message).toBe("the backend does not provide a required capability");
  });

  it("rejects banner corruption, invalid UTF-8, and oversized responses", async () => {
    const profile = localProfile();
    const options = {
      nowMs: 1_000,
      profile,
      requestId: "request-malformed-1",
      requiredCapabilities: ["agent_runtime.inspect"],
    };
    for (const value of [
      Buffer.from(`banner\n${JSON.stringify(responseFor(profile, options.requestId))}`),
      Buffer.from([0xc3, 0x28]),
    ]) {
      const error = await expectErrorCode(
        () => Promise.resolve(parseBackendTransportResponse(value, options)),
        "backend_transport_malformed_response",
      );
      expect(error.details?.reasonCode).toBeUndefined();
    }
    const empty = await expectErrorCode(
      () => Promise.resolve(parseBackendTransportResponse(Buffer.alloc(0), options)),
      "backend_transport_malformed_response",
    );
    expect(empty.details?.reasonCode).toBe("empty_response");
    await expectErrorCode(
      () =>
        Promise.resolve(
          parseBackendTransportResponse(
            Buffer.alloc(MAX_BACKEND_TRANSPORT_RESPONSE_BYTES + 1, 0x78),
            options,
          ),
        ),
      "backend_transport_output_limit",
    );
  });

  it("validates remote errors only after the backend handshake", async () => {
    const profile = localProfile();
    const response = responseFor(profile, "request-remote-error", {
      kind: "dure.backend.error",
      error: {
        code: "revision_conflict",
        message: "revision conflict",
        details: { disposition: "stale_generation", diagnostic: "retained" },
      },
    });
    delete response.result;
    const error = await expectErrorCode(
      () =>
        Promise.resolve(
          parseBackendTransportResponse(Buffer.from(JSON.stringify(response)), {
            nowMs: 1_000,
            profile,
            requestId: "request-remote-error",
          }),
        ),
      "backend_transport_remote_error",
    );
    expect(backendTransportErrorReport(error, profile)).toEqual({
      schemaVersion: 1,
      apiVersion: BACKEND_TRANSPORT_API_VERSION,
      kind: "dure.backend.transport_error",
      profile: { id: "local-primary", transport: "local" },
      error: {
        code: "backend_transport_remote_error",
        message: "the backend rejected the request",
        remoteCode: "revision_conflict",
        disposition: "stale_generation",
      },
    });
  });

  it.each([
    ["account_conversations_conflict", "conversation 1111 is in both places, so nothing was changed", true],
    ["account_conversation_missing", "its files are not there", true],
    ["account_switch_shares_conversations", "nobody agreed to that yet", true],
    ["account_conversations_io", "read /Users/name/private: denied", false],
    ["account_conversations_io", "read ~\\private: denied", false],
    ["revision_conflict", "private backend diagnostic", false],
    ["other_account_conversations_io", "private backend diagnostic", false],
  ])("shows the backend's own sentence for a sharing refusal without a path: %s, %s", async (code, message, shown) => {
    const profile = localProfile();
    const response = responseFor(profile, "request-sharing", {
      kind: "dure.backend.error", error: { code, message, details: { disposition: "terminal" } } });
    delete response.result;
    const error = await expectErrorCode(() => Promise.resolve(
      parseBackendTransportResponse(Buffer.from(JSON.stringify(response)), {
        nowMs: 1_000, profile, requestId: "request-sharing",
      }),
    ), "backend_transport_remote_error");
    expect(backendTransportErrorReport(error, profile).error).toEqual({ code: "backend_transport_remote_error",
      message: shown ? message : "the backend rejected the request", remoteCode: code, disposition: "terminal" });
  });

  const PROVIDER_SENTENCE = "thread/resume: thread/resume.excludeTurns requires experimentalApi capability";
  it.each([
    ["a backend on this computer", localProfile, "managed_provider_launch_failed",
      `provider command managed_provider_launch_failed: ${PROVIDER_SENTENCE}`,
      `managed_provider_launch_failed: ${PROVIDER_SENTENCE}`],
    // As `dure send` and the app's Chat say a provider's failure.
    ["a backend over SSH", remoteProfile, "managed_provider_launch_failed",
      "provider command managed_provider_launch_failed: spawn /home/name/.local/bin/codex: denied",
      "managed_provider_launch_failed: spawn /home/name/.local/bin/codex: denied"],
    ["a sentence with a control character", localProfile, "managed_provider_launch_failed",
      "provider command managed_provider_launch_failed: Codex said \u009b31m no",
      "managed_provider_launch_failed: Codex said  31m no"],
    ["a message in another shape", localProfile, "managed_provider_launch_failed",
      "private backend diagnostic", "managed_provider_launch_failed"],
  ])("says why a Chat's provider failed, from %s", async (_name, makeProfile, providerCode, message, shown) => {
    const profile = makeProfile();
    const response = responseFor(profile, "request-provider", { kind: "dure.backend.error",
      error: { code: "agent_conversation_provider_failed", message,
        details: { disposition: "terminal", providerCode } } });
    delete response.result;
    const error = await expectErrorCode(() => Promise.resolve(
      parseBackendTransportResponse(Buffer.from(JSON.stringify(response)), {
        nowMs: 1_000, profile, requestId: "request-provider",
      }),
    ), "backend_transport_remote_error");
    expect(backendTransportErrorReport(error, profile).error).toEqual({ code: "backend_transport_remote_error",
      message: shown, remoteCode: "agent_conversation_provider_failed", providerCode, disposition: "terminal" });
  });

  it.each([
    ["another refusal", "agent_conversation_conflict", "managed_provider_launch_failed"],
    ["a provider code that is no token", "agent_conversation_provider_failed", `${"x".repeat(256)}…`],
  ])("keeps the backend's words of %s to itself", async (_name, code, providerCode) => {
    const profile = localProfile();
    const response = responseFor(profile, "request-provider", { kind: "dure.backend.error",
      error: { code, message: `provider command ${providerCode}: private backend diagnostic`,
        details: { disposition: "terminal", providerCode } } });
    delete response.result;
    const error = await expectErrorCode(() => Promise.resolve(
      parseBackendTransportResponse(Buffer.from(JSON.stringify(response)), {
        nowMs: 1_000, profile, requestId: "request-provider",
      }),
    ), "backend_transport_remote_error");
    expect(backendTransportErrorReport(error, profile).error).toEqual({ code: "backend_transport_remote_error",
      message: "the backend rejected the request", remoteCode: code, disposition: "terminal" });
  });

  it.each(["dispatch_completed", "private /Users/name/path", "secret\nvalue", "x".repeat(129)])(
    "only exposes bounded semantic backend reason codes: %s",
    async (reasonCode) => {
      const profile = localProfile();
      const response = responseFor(profile, "request-reason-code", {
        kind: "dure.backend.error",
        error: {
          code: "orchestration_state_conflict",
          message: "private backend diagnostic",
          details: { reasonCode, secret: "must-not-escape", disposition: "terminal" },
        },
      });
      delete response.result;
      const error = await expectErrorCode(() => Promise.resolve(
        parseBackendTransportResponse(Buffer.from(JSON.stringify(response)), {
          nowMs: 1_000, profile, requestId: "request-reason-code",
        }),
      ), "backend_transport_remote_error");
      const report = backendTransportErrorReport(error, profile).error;
      expect(report.reasonCode).toBe(reasonCode === "dispatch_completed" ? reasonCode : undefined);
      expect(JSON.stringify(report)).not.toContain("private");
      expect(JSON.stringify(report)).not.toContain("must-not-escape");
    },
  );

  it.each([
    ["integration_document_missing", "managed-provider-integrations-v1.json", true],
    ["integration_document_missing", "channels/dev-a1/managed-provider-integrations-v1.json", true],
    ["integration_document_missing", "/Users/name/.dure/managed-provider-integrations-v1.json", false],
    ["integration_document_missing", "channels/../../etc/managed-provider-integrations-v1.json", false],
    ["private /Users/name/path", "other-file.json", false],
  ])("only exposes a bounded integration requirement %s and relative document %s", async (requirement, integrationFile, kept) => {
    const profile = localProfile();
    const response = responseFor(profile, "request-integration-refusal", {
      kind: "dure.backend.error",
      error: {
        code: "agent_spawn_provider_preflight_failed",
        message: "private backend diagnostic",
        details: {
          reasonCode: "provider_runtime_integration_unavailable",
          requirement,
          integrationFile,
          disposition: "retry_same",
        },
      },
    });
    delete response.result;
    const error = await expectErrorCode(() => Promise.resolve(
      parseBackendTransportResponse(Buffer.from(JSON.stringify(response)), {
        nowMs: 1_000, profile, requestId: "request-integration-refusal",
      }),
    ), "backend_transport_remote_error");
    const report = backendTransportErrorReport(error, profile).error;
    expect(report.reasonCode).toBe("provider_runtime_integration_unavailable");
    expect(report.requirement).toBe(requirement.startsWith("private") ? undefined : requirement);
    expect(report.integrationFile).toBe(kept ? integrationFile : undefined);
    expect(JSON.stringify(report)).not.toContain("/Users/name");
  });

  it.each([
    [{ file: "~/.codex/config.toml", problem: "invalid" }, true],
    [{ file: "managed-backend-hooks", problem: "unsafe" }, true],
    [{ file: "channels/dev-a1/managed-backend-hooks/managed-pi-launch.sh", problem: "unwritable" }, true],
    [{ file: "/Users/name/.codex/config.toml", problem: "invalid" }, false],
    [{ file: "managed-backend-hooks/../../private", problem: "unwritable" }, false],
    [{ file: "~/.codex/config.toml", problem: "private /Users/name" }, false],
  ])("only exposes the file a backend left a provider out for by a known name: %j", (integrationFault, kept) => {
    const profile = localProfile();
    const response = responseFor(profile, "request-integration-fault", {
      kind: "dure.backend.error",
      error: {
        code: "agent_spawn_provider_preflight_failed",
        message: "private backend diagnostic",
        details: {
          reasonCode: "provider_runtime_integration_unavailable",
          requirement: "integration_provider_unpublished",
          integrationFault: { ...integrationFault, extra: "private" },
          disposition: "retry_same",
        },
      },
    });
    delete response.result;
    let refusal;
    try {
      parseBackendTransportResponse(Buffer.from(JSON.stringify(response)), {
        nowMs: 1_000, profile, requestId: "request-integration-fault",
      });
    } catch (error) {
      refusal = error;
    }
    const report = backendTransportErrorReport(refusal, profile).error;
    expect(report.requirement).toBe("integration_provider_unpublished");
    expect(report.integrationFault).toEqual(kept ? integrationFault : undefined);
    expect(JSON.stringify(report)).not.toContain("private");
  });

  it.each([["build-box-lan", true], ["a server\nname", false], [7, false]])(
    "keeps the profile a second consent is refused for only as a profile ID: %s", (throughProfileId, kept) => {
      const profile = localProfile();
      const response = responseFor(profile, "request-same-backend", {
        kind: "dure.backend.error",
        error: {
          code: "client_link_consent_same_backend", message: "refused",
          details: { throughProfileId, disposition: "terminal" },
        },
      });
      delete response.result;
      let refusal;
      try {
        parseBackendTransportResponse(Buffer.from(JSON.stringify(response)), {
          nowMs: 1_000, profile, requestId: "request-same-backend",
        });
      } catch (error) {
        refusal = error;
      }
      expect(refusal.details.code).toBe("client_link_consent_same_backend");
      expect(refusal.details.throughProfileId).toBe(kept ? throughProfileId : undefined);
    },
  );

  it("keeps a busy refusal's bounded background work and drops a malformed one", async () => {
    const profile = localProfile();
    const refusal = (backgroundWork) => {
      const response = responseFor(profile, "request-background-work", {
        kind: "dure.backend.error",
        error: {
          code: "agent_runtime_source_busy",
          message: "busy",
          details: { reasonCode: "agent_background_work", disposition: "retry_same", backgroundWork },
        },
      });
      delete response.result;
      try {
        parseBackendTransportResponse(Buffer.from(JSON.stringify(response)), {
          nowMs: 1_000, profile, requestId: "request-background-work",
        });
      } catch (error) {
        return backendTransportErrorReport(error, profile).error;
      }
      throw new Error("expected a remote error");
    };
    const counts = { subagents: 1, workflows: 0, shells: 2, monitors: 0 };
    const report = refusal({
      items: [
        { id: "shell-1", kind: "shell", label: "Run the\u001b[31m checks\n", startedUnixMs: 5,
          steps: null, tokens: null, command: "must-not-escape" },
        { id: "a7f3", kind: "subagent", label: null, startedUnixMs: 6, steps: { done: 1, total: 3 }, tokens: 9 },
      ],
      counts, truncated: false,
    });
    expect(report.backgroundWork).toEqual({
      items: [
        { id: "shell-1", kind: "shell", label: "Run the [31m checks", startedUnixMs: 5 },
        { id: "a7f3", kind: "subagent", label: null, startedUnixMs: 6 },
      ],
      counts, truncated: true,
    });
    expect(JSON.stringify(report)).not.toContain("must-not-escape");
    for (const malformed of [
      undefined,
      { items: [], counts, truncated: false },
      { items: [{ id: "../x", kind: "shell", label: null, startedUnixMs: 1 }], counts },
      { items: [{ id: "x", kind: "teammate", label: null, startedUnixMs: 1 }], counts },
      { items: [{ id: "x", kind: "shell", label: null, startedUnixMs: 1 }], counts: { ...counts, shells: -1 } },
    ]) {
      expect(refusal(malformed)).not.toHaveProperty("backgroundWork");
    }
    const none = { subagents: 0, workflows: 0, shells: 0, monitors: 0 };
    const cron = { id: "e5a8992b", schedule: "41 * * * *\u001b[0m", recurring: true, createdUnixMs: 7,
      prompt: "must-not-escape" };
    const scheduledOnly = refusal({ items: [], counts: none, truncated: false, scheduled: [cron] });
    expect(scheduledOnly.backgroundWork).toEqual({
      items: [], counts: none, truncated: false,
      scheduled: [{ id: "e5a8992b", schedule: "41 * * * * [0m", recurring: true, createdUnixMs: 7 }],
    });
    expect(JSON.stringify(scheduledOnly)).not.toContain("must-not-escape");
    // The session Host's own word on whether anything else holds it.
    for (const [sent, kept] of [[true, true], [false, false], ["yes", undefined]]) {
      expect(refusal({ items: [], counts: none, truncated: false, scheduled: [cron], scheduledOnly: sent })
        .backgroundWork.scheduledOnly).toBe(kept);
    }
    for (const scheduled of [
      [{ ...cron, id: "../x" }],
      [{ ...cron, recurring: "yes" }],
      [{ ...cron, createdUnixMs: -1 }],
      { 0: cron },
    ]) {
      expect(refusal({ items: [], counts: none, truncated: false, scheduled })).not.toHaveProperty("backgroundWork");
    }
  });

  it("fails closed when SSH references or endpoint forwarding are unavailable", async () => {
    const profile = remoteProfile();
    await expectErrorCode(
      () =>
        performBackendProfileRequest(profile, {
          body: {},
          operation: "agent_runtime.inspect",
          requestId: "request-no-reference",
        }),
      "backend_transport_reference_unavailable",
    );

    const unsupported = remoteProfile({
      transport: {
        ...profile.transport,
        endpoint: { kind: "windows_named_pipe", name: "\\\\.\\pipe\\dure" },
      },
    });
    await expectErrorCode(
      () =>
        Promise.resolve(
          buildBackendSshArgv(unsupported, {
            identityFile: "/private/tmp/dure-identity",
            knownHostsFile: "/private/tmp/dure-known-hosts",
          }),
        ),
      "backend_transport_endpoint_unsupported",
    );
  });

  it("keeps the transport free of legacy/app authority and shell execution", () => {
    const source = readFileSync(modulePath, "utf8");
    expect(source).not.toMatch(/HEBBIAN_/);
    expect(source).not.toMatch(/(?:server\.json|agents\.json)/);
    expect(source).not.toMatch(/\bshell\s*:\s*true\b/);
    expect(source).not.toMatch(/\b(?:exec|execFile)\s*\(/);
  });
});
