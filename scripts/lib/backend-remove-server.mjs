// A computer with a backend profile for a server, and that server as `dure
// backend remove` sees it over SSH: what its scripts print, and what its
// backend answers.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect } from "vitest";
import { HOST_RELEASES_SCRIPT, HOST_REMOVE_FACTS_SCRIPT } from "../../cli/lib/backend-remove-host.mjs";
import { planBackendRemoval } from "../../cli/lib/backend-remove.mjs";
import { sshBackendProfile } from "./dure-cli-ssh-fixture.mjs";

export const RELEASE = "0.2.144+3d6680f524300276";
export const GENERATION = `local-v1-${"a".repeat(32)}`;

export const FACTS = [
  "system=Linux", "home=/home/dure", `release=271360 ${RELEASE}`, "current=works", "command=dure", "service=present",
  "chatRuntimeKiB=297984", "dataKiB=299008", "settings=~/.claude.json",
  "read=all", "",
].join("\n");
/** What the release in use there says of itself. */
export const LISTED = `releases=${JSON.stringify({
  kind: "dure.releases", unrecognized: [], leftovers: [],
  releases: [{ id: RELEASE, bytes: 271360 * 1024, changed: false, uses: [{ use: "current", by: ["current"] }] }],
})}`;

export const success = (stdout) => ({ kind: "success", stdout: Buffer.from(stdout) });

export const CAPABILITIES = [
  "backend.transport.ssh_gateway", "phone_hub.v1", "schedule.list", "sessions.list", "sessions.list.pagination_v1",
  "storage.v1", "storage.time_limit.v1",
];

/** The profiles of a computer in `root`: `build` and `build-2` reach one
 * server, and `other` another. */
export function writeComputer(root, { pinned = CAPABILITIES } = {}) {
  const knownHosts = join(root, "known_hosts");
  writeFileSync(knownHosts, "build.example.test ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIpinned\n", { mode: 0o600 });
  const profile = (id, overrides = {}) => sshBackendProfile({
    id, host: "build.example.test", backendId: "dure-local", generation: GENERATION,
    capabilities: pinned, ...overrides,
  });
  const catalog = {
    schemaVersion: 1, kind: "dure.backend_profiles",
    profiles: [
      { ...profile("other", { host: "other.example.test" }), default: true }, profile("build"), profile("build-2"),
    ],
  };
  writeFileSync(join(root, "backend-profiles.json"), JSON.stringify(catalog), { mode: 0o600 });
  writeFileSync(join(root, "backend-ssh-references.json"), JSON.stringify({
    schemaVersion: 1, kind: "dure.backend_ssh_references",
    references: ["build", "build-2", "other"].map((id) => ({
      reference: `known-hosts-profile:${id}`, kind: "known_hosts_file", path: knownHosts,
    })),
  }), { mode: 0o600 });
}

/** A computer, in the folder `root`, whose profiles `build` and `build-2` reach one server, and that
 * server: `facts`, `releases` and `worktrees` as its scripts answer, `answers`
 * by operation, and `run` is what a removal's script does there. */
export function computerOf(root, {
  facts = FACTS, releases = LISTED, worktrees = "read=all\n", answers = {}, ssh = null, generation = GENERATION,
  pinned = null, capabilities = CAPABILITIES, run = null,
} = {}) {
  writeComputer(root, { pinned: pinned ?? capabilities });
  const asked = [];
  const sshExchange = async (argv, input, options) => {
    if (ssh) return ssh;
    if (argv.at(-1) === "/bin/sh -s") {
      const script = input.toString("utf8");
      if (script === HOST_REMOVE_FACTS_SCRIPT) return success(facts);
      if (script === HOST_RELEASES_SCRIPT) return typeof releases === "string" ? success(releases) : releases;
      asked.push(script);
      if (run && !script.startsWith("# dure-backend-remove worktrees")) return run(script, options);
      expect(script).toMatch(/^# dure-backend-remove worktrees\nset -- /);
      return typeof worktrees === "string" ? success(worktrees) : worktrees;
    }
    const request = JSON.parse(input.toString("utf8"));
    asked.push(request.operation);
    const given = answers[request.operation];
    const answer = typeof given === "function" ? given(request.body) : {
      "backend.ping": { schemaVersion: 1, status: "ready" },
      "sessions.list": { schemaVersion: 1, complete: true, sessions: [] },
      "schedule.list": { schemaVersion: 1, complete: true, schedules: [] },
      "phone_hub.devices": { schemaVersion: 1, devices: [] },
      "phone_hub.team_list": { schemaVersion: 1, organizations: [] },
      "phone_hub.status": { schemaVersion: 1, features: ["host_off.v1"] },
      "storage.inspect": { schemaVersion: 1, repositories: [] },
      ...answers,
    }[request.operation];
    const refused = answer?.refused;
    return success(JSON.stringify({
      schemaVersion: 1, apiVersion: "dure.backend-transport/v1", requestId: request.requestId,
      kind: refused ? "dure.backend.error" : "dure.backend.response",
      backend: {
        id: "dure-local", generation, protocol: { major: 1, minor: 0 }, observedAtMs: Date.now(),
        capabilities,
      },
      ...(refused ? { error: { code: refused, message: "refused" } } : { result: answer }),
    }));
  };
  return {
    root, asked,
    given: { environment: { DURE_HOME: root }, sshExchange },
    plan: () => planBackendRemoval({ profileId: "build" }, { environment: { DURE_HOME: root }, sshExchange }),
  };
}
