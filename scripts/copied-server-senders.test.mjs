import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

const ROOT = new URL("..", import.meta.url);
/** The calls about an account's own servers (#2557). A copied server takes its
 * token along, so only the app on the computer whose accounts these are sends
 * them: no phone, no linked backend, no relay, and no CLI command. */
const CALL = /credential_profile\.servers\b\.?([\w{}$]*)/g;

describe("who sends the calls about an account's servers", () => {
  it("is the app here, and the CLI for the names alone", () => {
    const files = execFileSync("git", ["ls-files", "-z", "cli", "crates", "hmux", "mobile", "packages", "src", "src-tauri"],
      { cwd: ROOT, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 }).split("\0");
    const named = {};
    for (const file of files.filter((name) => /\.(rs|json|mjs|ts|tsx|js|swift|kt)$/.test(name))) {
      let text;
      try { text = readFileSync(new URL(file, ROOT), "utf8"); } catch { continue; }
      const calls = [...new Set([...text.matchAll(CALL)].map(([, call]) => call))].sort();
      if (calls.length) named[file] = calls.join(" ");
    }
    const backend = "crates/dure-app/control-plane/src/";
    expect(named).toEqual({
      "cli/lib/control-plane-build-identity.json": "v1",
      "cli/lib/servers-staying.mjs": "list v1",
      [`${backend}provider_credential_profile_servers.rs`]: "copy list",
      [`${backend}workflow_tests/account_server_tests.rs`]: "v1 {call}",
      "src-tauri/src/dure_backend_transport/operation_capability.rs": "copy list v1",
      // Under `local`, which goes to this computer's backend alone.
      "src-tauri/src/dure_backend_transport/operations.json": "copy list v1",
      "src/lib/ipc/dureAccountServers.test.ts": "copy list",
      "src/lib/ipc/dureAccountServers.ts": "copy list",
    });
  });
});
