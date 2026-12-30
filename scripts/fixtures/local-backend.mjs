import { chmodSync, mkdirSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { join } from "node:path";
import { BackendTransportError } from "../../cli/lib/backend-transport.mjs";
import { FUNCTIONAL_DEADLINE_MS } from "../lib/dure-cli-ssh-fixture.mjs";

// This machine's backend for a test that runs the real CLI: a catalog that
// names it and a Unix socket that answers for it.

/** Names a local backend that declares `capabilities` in the catalog of the
 * Dure home `root`, listening where the returned `socketPath` says. The CLI
 * checks the installed program of a backend it manages (`dure-local`) before
 * it sends there; one with another `backendId` it uses as the catalog says. */
export function managedLocalCatalog(root, capabilities, { backendId = "dure-local" } = {}) {
  const socketPath = join(root, "backend", "control-plane.sock");
  const profile = {
    id: "local",
    default: true,
    transport: { kind: "local", endpoint: { kind: "unix_socket", path: socketPath } },
    auth: { kind: "peer" },
    trust: { kind: "local_peer" },
    expected: {
      backendId,
      generation: `local-v1-${"1".repeat(32)}`,
      protocol: { minimum: { major: 1, minor: 0 }, maximum: { major: 1, minor: 0 } },
      capabilities,
    },
    deadlineMs: FUNCTIONAL_DEADLINE_MS,
  };
  mkdirSync(join(root, "backend"), { recursive: true, mode: 0o700 });
  writeFileSync(
    join(root, "backend-profiles.json"),
    JSON.stringify({ schemaVersion: 1, kind: "dure.backend_profiles", profiles: [profile] }),
    { mode: 0o600 },
  );
  return { profile, socketPath };
}

/** What `resultOf(request)` answers on the wire: its result, or the refusal a
 * BackendTransportError it throws carries. */
function answer(resultOf, request) {
  try {
    return { kind: "dure.backend.response", result: resultOf(request) };
  } catch (error) {
    if (!(error instanceof BackendTransportError)) throw error;
    return { kind: "dure.backend.error", error: { code: error.details.code, message: "refused by the fixture",
      details: { ...error.details.details, disposition: error.details.disposition } } };
  }
}

/** Answers each request with `resultOf(request)`, as this machine's backend,
 * and keeps the requests it got. */
export function localBackendServer(profile, resultOf) {
  const requests = [];
  const server = createServer((socket) => {
    let source = "";
    socket.on("data", (chunk) => {
      source += chunk.toString("utf8");
      if (!source.includes("\n")) return;
      const request = JSON.parse(source.trim());
      requests.push(request);
      socket.end(`${JSON.stringify({
        schemaVersion: 1,
        apiVersion: "dure.backend-transport/v1",
        requestId: request.requestId,
        backend: {
          id: profile.expected.backendId,
          generation: profile.expected.generation,
          protocol: { major: 1, minor: 0 },
          capabilities: profile.expected.capabilities,
          observedAtMs: Date.now(),
        },
        ...answer(resultOf, request),
      })}\n`);
    });
  });
  return { requests, server };
}

export function listen(server, socketPath) {
  return new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(socketPath, () => {
      server.off("error", reject);
      chmodSync(socketPath, 0o600);
      resolve();
    });
  });
}
