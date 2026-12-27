import { localEndpoint } from "./lib/dure-cli-local-backend-fixture.mjs";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  BACKEND_PROFILES_FILE,
  BACKEND_PROFILES_KIND,
  BACKEND_PROFILES_SCHEMA_VERSION,
  MAX_BACKEND_PROFILES_READ_BYTES,
  parseBackendProfiles,
} from "../cli/lib/backend-profiles.mjs";
import { replaceOwnerStateFile } from "../cli/lib/local-backend.mjs";
import { LocalBackendError } from "../cli/lib/local-backend-error.mjs";
import {
  LOCAL_BACKEND_ID,
  LOCAL_PROFILE_ID,
  readPastSwitch,
  recordCanonicalLocalProfile,
} from "../cli/lib/local-backend-profile.mjs";
import { readOwnerFile } from "../cli/lib/owner-file-read.mjs";

const failure = (code) => Object.assign(new Error(code), { code });
const temporaryRoots = [];

afterEach(() => {
  while (temporaryRoots.length > 0) {
    rmSync(temporaryRoots.pop(), { recursive: true, force: true });
  }
});

const endpoints = new Map();
function makeLocalProfile(generation, { defaultProfile = true, capabilities = ["agent_spawn.list"] } = {}) {
  if (!endpoints.has(generation)) endpoints.set(generation, localEndpoint(`/tmp/cp.${generation}.sock`, generation));
  return {
    id: LOCAL_PROFILE_ID,
    default: defaultProfile,
    transport: {
      kind: "local",
      endpoint: { ...endpoints.get(generation) },
    },
    auth: { kind: "peer" },
    trust: { kind: "local_peer" },
    expected: {
      backendId: LOCAL_BACKEND_ID,
      generation,
      protocol: {
        minimum: { major: 1, minor: 0 },
        maximum: { major: 1, minor: 0 },
      },
      capabilities,
    },
    deadlineMs: 185_000,
  };
}

function makeSshProfile(id, generation = "ssh-v1-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", defaultProfile = false) {
  return {
    id,
    default: defaultProfile,
    transport: {
      kind: "ssh",
      host: `${id}.example.com`,
      port: 22,
      user: "dure",
      endpoint: { kind: "unix_socket", path: `/home/user/.dure/backend/cp.${generation}.sock` },
    },
    auth: { kind: "identity_file", reference: `credential-profile:${id}` },
    trust: { kind: "known_hosts", reference: `known-hosts-profile:${id}` },
    expected: {
      backendId: `ssh-${id}`,
      generation,
      protocol: {
        minimum: { major: 1, minor: 0 },
        maximum: { major: 1, minor: 0 },
      },
      capabilities: ["agent_spawn.list"],
    },
    deadlineMs: 185_000,
  };
}

function catalogJson(profiles) {
  return `${JSON.stringify({
    schemaVersion: BACKEND_PROFILES_SCHEMA_VERSION,
    kind: BACKEND_PROFILES_KIND,
    profiles,
  }, null, 2)}\n`;
}

function createCatalogFile(profiles) {
  const root = mkdtempSync(join(tmpdir(), "dure-catalog-live-"));
  temporaryRoots.push(root);
  const path = join(root, BACKEND_PROFILES_FILE);
  writeFileSync(path, catalogJson(profiles), { mode: 0o600 });
  return path;
}

function recordIntoFile(path, expectedPrevious, currentProfile, isCanonical = (p) => p.id === LOCAL_PROFILE_ID && p.transport.kind === "local") {
  return recordCanonicalLocalProfile({
    expectedPrevious,
    currentProfile,
    isCanonical,
    parseCatalog: parseBackendProfiles,
    readCatalogSource: () => readOwnerFile(path, MAX_BACKEND_PROFILES_READ_BYTES),
    replaceCatalogSource: (next, source) => replaceOwnerStateFile(path, next, source),
    fail: (code) => { throw new LocalBackendError(code); },
  });
}

describe("reading the local backend while another command switches it", () => {
  it.each(["backend_profiles_config_changed", "local_backend_catalog_changed", "local_backend_descriptor_changed"])(
    "reads again after %s, with the same options", async (code) => {
      const options = { explicitId: "local" };
      const read = vi.fn().mockRejectedValueOnce(failure(code)).mockResolvedValue("profile");
      await expect(readPastSwitch(read, options)).resolves.toBe("profile");
      expect(read.mock.calls).toEqual([[options], [options]]);
    });

  it("gives up with the last failure when it changes each time", async () => {
    const read = vi.fn().mockRejectedValue(failure("local_backend_descriptor_changed"));
    await expect(readPastSwitch(read)).rejects.toMatchObject({ code: "local_backend_descriptor_changed" });
    expect(read).toHaveBeenCalledTimes(3);
  });

  it.each([
    ["any other failure", "recovering", undefined],
    ["an activation", "local_backend_descriptor_changed", { activation: { allowDowngrade: false } }],
  ])("does not repeat %s", async (_, code, options) => {
    const read = vi.fn().mockRejectedValue(failure(code));
    await expect(readPastSwitch(read, options)).rejects.toMatchObject({ code });
    expect(read).toHaveBeenCalledTimes(1);
  });
});

describe("recording an activated local backend against the live profile catalog (#2689)", () => {
  const gen1 = "local-v1-11111111111111111111111111111111";
  const gen2 = "local-v1-22222222222222222222222222222222";
  const gen3 = "local-v1-33333333333333333333333333333333";

  it("succeeds and preserves an unrelated profile added while activation was switching", () => {
    const previous = makeLocalProfile(gen1);
    const activated = makeLocalProfile(gen2, { capabilities: ["agent_spawn.list", "agent_spawn.send_delivery.v1"] });
    const sshExisting = makeSshProfile("server-a");
    const sshAdded = makeSshProfile("server-b");
    const path = createCatalogFile([previous, sshExisting]);

    // Simulate `dure profiles add server-b` writing to backend-profiles.json during activation.
    writeFileSync(path, catalogJson([previous, sshExisting, sshAdded]), { mode: 0o600 });

    const recorded = recordIntoFile(path, previous, activated);
    expect(recorded.profiles.map((p) => p.id)).toEqual(["local", "server-a", "server-b"]);
    expect(recorded.profiles.find((p) => p.id === "local")?.expected.generation).toBe(gen2);

    const onDisk = parseBackendProfiles(readFileSync(path, "utf8"));
    expect(onDisk.profiles.map((p) => p.id)).toEqual(["local", "server-a", "server-b"]);
    expect(onDisk.profiles.find((p) => p.id === "local")?.expected.generation).toBe(gen2);
  });

  it("succeeds and preserves an unrelated profile repinned or changed to default during activation", () => {
    const previous = makeLocalProfile(gen1, { defaultProfile: true });
    const activated = makeLocalProfile(gen2, { defaultProfile: true });
    const sshRepinned = makeSshProfile("server-a", "ssh-v1-bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", true);
    const path = createCatalogFile([previous, makeSshProfile("server-a")]);

    // Simulate another command repinning server-a and making it the default profile.
    writeFileSync(path, catalogJson([makeLocalProfile(gen1, { defaultProfile: false }), sshRepinned]), { mode: 0o600 });

    const recorded = recordIntoFile(path, previous, activated);
    expect(recorded.profiles.find((p) => p.id === "local")?.expected.generation).toBe(gen2);
    expect(recorded.profiles.find((p) => p.id === "local")?.default).toBe(false);
    expect(recorded.profiles.find((p) => p.id === "server-a")?.expected.generation).toBe("ssh-v1-bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb");
    expect(recorded.profiles.find((p) => p.id === "server-a")?.default).toBe(true);
  });

  it("succeeds when another command already recorded the same activated backend meanwhile", () => {
    const previous = makeLocalProfile(gen1);
    const activated = makeLocalProfile(gen2, { capabilities: ["agent_spawn.list", "agent_spawn.send_delivery.v1"] });
    const path = createCatalogFile([previous]);

    // Another command recorded the same generation with fewer capabilities first.
    writeFileSync(path, catalogJson([makeLocalProfile(gen2, { capabilities: ["agent_spawn.list"] }), makeSshProfile("server-c")]), { mode: 0o600 });
    const upgraded = recordIntoFile(path, previous, activated);
    expect(upgraded.profiles.find((p) => p.id === "local")?.expected.capabilities).toEqual([
      "agent_spawn.list",
      "agent_spawn.send_delivery.v1",
    ]);
    expect(upgraded.profiles.map((p) => p.id)).toEqual(["local", "server-c"]);

    // And when the exact profile is already recorded, no error is thrown.
    const alreadyRecorded = recordIntoFile(path, previous, activated);
    expect(alreadyRecorded.profiles.find((p) => p.id === "local")?.expected.generation).toBe(gen2);
  });

  it("retries when an unrelated catalog write races with the atomic replace", () => {
    const previous = makeLocalProfile(gen1);
    const activated = makeLocalProfile(gen2);
    const sshAdded = makeSshProfile("server-race");
    let currentSource = catalogJson([previous]);
    let replaceCalls = 0;

    const recorded = recordCanonicalLocalProfile({
      expectedPrevious: previous,
      currentProfile: activated,
      isCanonical: (profile) => profile.id === LOCAL_PROFILE_ID,
      parseCatalog: parseBackendProfiles,
      readCatalogSource: () => currentSource,
      replaceCatalogSource: (next) => {
        replaceCalls += 1;
        if (replaceCalls === 1) {
          // Simulate an unrelated profile write landing right before rename.
          currentSource = catalogJson([previous, sshAdded]);
          throw new LocalBackendError("local_backend_catalog_changed");
        }
        currentSource = next;
      },
      fail: (code) => { throw new LocalBackendError(code); },
    });

    expect(replaceCalls).toBe(2);
    expect(recorded.profiles.map((p) => p.id)).toEqual(["local", "server-race"]);
    expect(recorded.profiles.find((p) => p.id === "local")?.expected.generation).toBe(gen2);
  });

  it("still fails with local_backend_catalog_changed when another command recorded a different backend for local", () => {
    const previous = makeLocalProfile(gen1);
    const activated = makeLocalProfile(gen2);
    const different = makeLocalProfile(gen3);
    const path = createCatalogFile([previous]);

    writeFileSync(path, catalogJson([different]), { mode: 0o600 });

    expect(() => recordIntoFile(path, previous, activated)).toThrowError(
      expect.objectContaining({ code: "local_backend_catalog_changed" }),
    );
    // The other command's newer backend record must stay untouched.
    const onDisk = parseBackendProfiles(readFileSync(path, "utf8"));
    expect(onDisk.profiles.find((p) => p.id === "local")?.expected.generation).toBe(gen3);
  });

  it("still fails with local_backend_catalog_changed when local was removed or replaced by a non-managed profile", () => {
    const previous = makeLocalProfile(gen1);
    const activated = makeLocalProfile(gen2);
    const path = createCatalogFile([previous]);

    // Case 1: local removed.
    writeFileSync(path, catalogJson([makeSshProfile("server-a", "ssh-v1-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", true)]), { mode: 0o600 });
    expect(() => recordIntoFile(path, previous, activated)).toThrowError(
      expect.objectContaining({ code: "local_backend_catalog_changed" }),
    );

    // Case 2: local replaced with a non-canonical SSH profile.
    writeFileSync(path, catalogJson([makeSshProfile(LOCAL_PROFILE_ID, "ssh-v1-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", true)]), { mode: 0o600 });
    expect(() => recordIntoFile(path, previous, activated)).toThrowError(
      expect.objectContaining({ code: "local_backend_catalog_changed" }),
    );

    // Case 3: catalog deleted.
    rmSync(path);
    expect(() => recordIntoFile(path, previous, activated)).toThrowError(
      expect.objectContaining({ code: "local_backend_catalog_changed" }),
    );
  });
});
