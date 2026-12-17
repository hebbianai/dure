import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import {
  AUTOMATIC_REPIN_REFUSALS,
  automaticRepinRefusal,
  observeBackendInstance,
} from "../cli/lib/backend-instance.mjs";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { sshBackendProfile } from "./lib/dure-cli-ssh-fixture.mjs";

const INSTANCE = `backend-scope-${"a1".repeat(24)}`;
const OTHER = `backend-scope-${"b2".repeat(24)}`;
const roots = [];

afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});

function environment() {
  const root = mkdtempSync(join(tmpdir(), "dure-backend-instance-"));
  roots.push(root);
  return { DURE_HOME: root };
}

/** A backend that answers each operation from `results`, or throws its error. */
function answering(results, generation = "remote-generation-1") {
  const operations = [];
  const request = async (_profile, { operation }) => {
    operations.push(operation);
    const result = results[operation];
    if (result instanceof Error) throw result;
    return { backend: { generation }, result };
  };
  return { operations, request };
}

describe("observeBackendInstance", () => {
  it("reads the backend's data scope as its instance, and its release", async () => {
    const backend = answering({
      "backend.scope": { schemaVersion: 1, scopeId: INSTANCE },
      "backend.release": { schemaVersion: 1, version: "0.2.140" },
    });

    expect(await observeBackendInstance({
      profile: sshBackendProfile(), environment: environment(), request: backend.request,
    })).toEqual({ instanceId: INSTANCE, release: "0.2.140" });
    expect(backend.operations).toEqual(["backend.scope", "backend.release"]);
  });

  it.each([
    ["another generation's answer", answering({ "backend.scope": { schemaVersion: 1, scopeId: INSTANCE } }, "remote-generation-2")],
    ["a malformed scope", answering({ "backend.scope": { schemaVersion: 1, scopeId: "scope-1" } })],
    ["a refused request", answering({ "backend.scope": new BackendTransportError("backend_transport_unavailable") })],
  ])("reads no instance from %s", async (_, backend) => {
    expect(await observeBackendInstance({
      profile: sshBackendProfile(), environment: environment(), request: backend.request,
    })).toEqual({ instanceId: null, release: null });
  });
});

describe("automaticRepinRefusal", () => {
  const pinned = { instanceId: INSTANCE, release: "0.2.140" };

  it.each([
    ["the same release", { instanceId: INSTANCE, release: "0.2.140" }],
    ["a newer release", { instanceId: INSTANCE, release: "0.2.141" }],
  ])("lets the same instance on %s be pinned", (_, running) => {
    expect(automaticRepinRefusal(pinned, running)).toBeNull();
  });

  it.each([
    ["another install", { instanceId: OTHER, release: "0.2.141" }, AUTOMATIC_REPIN_REFUSALS.otherInstall],
    ["an older release", { instanceId: INSTANCE, release: "0.2.139" }, AUTOMATIC_REPIN_REFUSALS.olderRelease],
    // Neither check can be made: not another install, nor an older release.
    ["an instance that can't be read", { instanceId: null, release: "0.2.141" }, AUTOMATIC_REPIN_REFUSALS.unchecked],
    ["a release that can't be read", { instanceId: INSTANCE, release: null }, AUTOMATIC_REPIN_REFUSALS.unchecked],
  ])("refuses %s", (_, running, refusal) => {
    expect(automaticRepinRefusal(pinned, running)).toBe(refusal);
  });

  it.each([
    ["nothing", undefined],
    ["no instance", { release: "0.2.140" }],
    ["no release", { instanceId: INSTANCE }],
  ])("refuses when the pin recorded %s", (_, recorded) => {
    expect(automaticRepinRefusal(recorded, { instanceId: INSTANCE, release: "0.2.141" }))
      .toBe(AUTOMATIC_REPIN_REFUSALS.unrecorded);
  });
});
