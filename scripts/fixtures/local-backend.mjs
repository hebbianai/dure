import { chmodSync, mkdirSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { join } from "node:path";
import { FUNCTIONAL_DEADLINE_MS } from "../lib/dure-cli-ssh-fixture.mjs";

// This machine's backend for a test that runs the real CLI: a catalog that
// names it and a Unix socket that answers for it.

/** Names a local backend that declares `capabilities` in the catalog of the
 * Dure home `root`, listening where the returned `socketPath` says. */
export function managedLocalCatalog(root, capabilities) {
  const socketPath = join(root, "backend", "control-plane.sock");
  const profile = {
    id: "local",
    default: true,
    transport: { kind: "local", endpoint: { kind: "unix_socket", path: socketPath } },
    auth: { kind: "peer" },
    trust: { kind: "local_peer" },
    expected: {
      backendId: "dure-local",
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
        kind: "dure.backend.response",
        requestId: request.requestId,
        backend: {
          id: profile.expected.backendId,
          generation: profile.expected.generation,
          protocol: { major: 1, minor: 0 },
          capabilities: profile.expected.capabilities,
          observedAtMs: Date.now(),
        },
        result: resultOf(request),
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
