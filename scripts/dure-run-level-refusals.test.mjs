import { describe, expect, it } from "vitest";
import { spawnFailureDetail } from "../cli/lib/agent-spawn-refusals.mjs";
import { remoteRefusalDetails } from "../cli/lib/backend-transport-error.mjs";
import { allFullUntil, providerRefusal, validProviderNotice } from "../cli/lib/contracts/launch-provider.mjs";

const code = "agent_spawn_no_provider_room";
const nextRoomAtMs = Date.now() + 3600000;
const logins = [{ providerId: "codex", executionProfile: { kind: "provider_default" },
  reason: "limit", limit: { window: "weekly", resetsAtMs: nextRoomAtMs } }];
const services = [{ providerId: "kimi", reason: "unconfirmed" }];
const read = (details) => remoteRefusalDetails({}, { code, details }, providerRefusal);
const refusal = (details) => spawnFailureDetail({ remoteCode: code, ...read(details) }).message;

describe("refused work levels", () => {
  it("keeps actual logins and services without a login separate", () => {
    const mixed = { logins, services, nextRoomAtMs };
    expect(providerRefusal(mixed)).toEqual(mixed);
    expect(allFullUntil(read(mixed), Date.now())).toBeUndefined();
    const message = refusal(mixed);
    expect(message).toContain("kimi — couldn’t confirm sign-in");
    expect(message).toContain("codex (default account) — full until");
    expect(message).not.toContain("No account has room until");
    expect(message).toContain("manually");
    expect(validProviderNotice({ reason: "only_login", leftOut: services })).toBe(false);
  });

  it("discards only an unreadable list and keeps the reset time", () => {
    for (const bad of [null, false, [null], [{ ...services[0], extra: true }], [{ providerId: "x", reason: "bad\ntext" }]]) {
      expect(providerRefusal({ services: bad, logins, nextRoomAtMs })).toEqual({ logins, nextRoomAtMs });
      expect(providerRefusal({ logins: bad, services, nextRoomAtMs })).toEqual({ services, nextRoomAtMs });
    }
  });

  it("explains a missing service and keeps an unknown reason general", () => {
    const message = (reason) => refusal({ logins: [], services: [{ providerId: "grok", reason }] });
    expect(message("not_listed")).toContain("grok — not listed for this kind of work");
    expect(message("unconfirmed")).toContain("grok — couldn’t confirm sign-in");
    expect(message("future")).toContain("grok — not available");
    expect(message("future")).not.toContain("default account");
    expect(refusal({ logins: [], services: [] })).toContain("Change the kind");
  });

  it("keeps plain Auto unchanged and permits a reset only when all are full", () => {
    const plain = { logins, nextRoomAtMs };
    expect(providerRefusal(plain)).toEqual(plain);
    expect(refusal(plain)).toContain("so Auto started nothing");
    expect(allFullUntil({ ...plain, services: [] }, Date.now())).toEqual(nextRoomAtMs);
    expect(refusal({ ...plain, services: [] })).toContain("so nothing started.");
    expect(refusal({ ...plain, services: [] })).not.toContain("Auto");
  });
});
