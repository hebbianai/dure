import { describe, expect, it, vi } from "vitest";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { CLIENT_LINK_CAPABILITY, PROFILE_MESSAGES_HELP, parseProfileMessagesArgs, runProfileMessages } from "../cli/lib/profile-messages-command.mjs";

const backend = (capabilities = [CLIENT_LINK_CAPABILITY]) => ({ profile: { id: "local", expected: { capabilities } }, transportOptions: {} });
const profiles = [{ id: "build-box", transport: { kind: "ssh", host: "build.example.test", user: "runner" } }];
const consent = { consentId: "0".repeat(32), profileId: "build-box", scope: "introduced", grantedVia: "terminal",
  grantedAtMs: Date.UTC(2026, 11, 14), destination: { host: "build.example.test", port: 22, user: "runner" }, hostKeyPin: "a".repeat(64) };

function run(rest, overrides = {}) {
  const output = [];
  const request = overrides.request ?? vi.fn(async (_profile, { operation }) =>
    ({ result: operation === "client_link.consents" ? { consents: overrides.consents ?? [] } : { removed: true } }));
  const result = runProfileMessages(rest, {
    backend: backend(), profiles, environment: {}, isTty: true, readLine: async () => "build.example.test",
    stdout: (text) => output.push(text), request, ...overrides,
  });
  return { result, output, request };
}

describe("dure profiles messages", () => {
  it("reads its words", () => {
    expect(parseProfileMessagesArgs(["build-box"])).toEqual({ profileId: "build-box", action: "show", scope: "introduced" });
    expect(parseProfileMessagesArgs(["build-box", "on", "--scope", "any"])).toEqual({ profileId: "build-box", action: "on", scope: "any" });
    for (const bad of [[], ["build-box", "maybe"], ["build-box", "off", "--scope", "any"], ["build-box", "on", "--scope", "all"]]) {
      expect(() => parseProfileMessagesArgs(bad), bad.join(" ")).toThrow(/Usage/);
    }
  });

  it("says whether a consent holds, and turns it off from anywhere", async () => {
    const shown = run(["build-box"], { consents: [{ consent, holds: true }] });
    await shown.result;
    expect(shown.output.join("")).toMatch(/may message the agents this computer introduced to it\. Turned on from a terminal/);
    const stale = run(["build-box"], { consents: [{ consent, holds: false }] });
    await stale.result;
    expect(stale.output.join("")).toMatch(/no longer holds: the profile now points elsewhere or pins another host key, or this Dure takes consent only from the Dure app/);
    const none = run(["build-box"]);
    await none.result;
    expect(none.output.join("")).toBe("Agents on build-box can't message your agents.\n");
    const off = run(["build-box", "off"], { environment: { DURE_AGENT_ID: "agent-1" }, isTty: false });
    await off.result;
    expect(off.request.mock.calls[0][1]).toMatchObject({ operation: "client_link.consent.remove", body: { profileId: "build-box" } });
  });

  it("turns it on only for a person at a terminal who typed the host", async () => {
    const on = run(["build-box", "on", "--scope", "any"]);
    await expect(on.result).resolves.toBe(0);
    expect(on.request.mock.calls[0][1]).toEqual({
      operation: "client_link.consent.put",
      body: { schemaVersion: 1, profileId: "build-box", scope: "any", grantedVia: "terminal", typedHost: "build.example.test" },
      requiredCapabilities: [CLIENT_LINK_CAPABILITY],
    });
    expect(on.output.join("")).toBe("Agents on build-box may now message any of your agents.\n");
    for (const [overrides, code] of [
      [{ environment: { DURE_AGENT_ID: "agent-1" } }, "profile_messages_inside_agent"],
      [{ environment: { HMUX_SESSION_ID: "session-1", HMUX_WORKSPACE_ID: "workspace-1" } }, "profile_messages_inside_agent"],
      [{ isTty: false }, "profile_messages_not_interactive"],
      [{ readLine: async () => "build.example.test.evil" }, "profile_messages_host_mismatch"],
      [{ profiles: [] }, "profile_messages_not_remote"],
      [{ backend: backend([]) }, "profile_messages_unsupported"],
    ]) {
      const refused = run(["build-box", "on"], overrides);
      await expect(refused.result).rejects.toMatchObject({ code });
      expect(refused.request.mock.calls.filter(([, { operation }]) => operation === "client_link.consent.put")).toEqual([]);
    }
  });

  it("says when only the app may turn it on, or when the backend takes no consent", async () => {
    for (const [remote, code] of [
      ["client_link_consent_needs_the_app", "profile_messages_needs_the_app"],
      ["client_link_consent_unavailable", "profile_messages_unavailable"],
    ]) {
      const request = vi.fn(async () => {
        throw new BackendTransportError("backend_transport_remote_error", { details: { code: remote } });
      });
      const { result } = run(["build-box", "on"], { request });
      await expect(result).rejects.toMatchObject({ code });
    }
  });

  it("says plainly what consent doesn't stop", () => {
    expect(PROFILE_MESSAGES_HELP).toMatch(/doesn't stop a\s+program running as you that changes Dure's own files/);
  });
});
