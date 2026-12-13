import { describe, expect, it, vi } from "vitest";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { CLIENT_LINK_CAPABILITY, PROFILE_MESSAGES_HELP, parseProfileMessagesArgs, runProfileMessages } from "../cli/lib/profile-messages-command.mjs";

const backend = (capabilities = [CLIENT_LINK_CAPABILITY]) => ({ profile: { id: "local", expected: { capabilities } }, transportOptions: {} });
const profiles = [{ id: "build-box", transport: { kind: "ssh", host: "build.example.test", user: "runner" } }];
const consent = { consentId: "0".repeat(32), profileId: "build-box", scope: "introduced", grantedVia: "terminal",
  grantedAtMs: Date.UTC(2026, 11, 14), destination: { host: "build.example.test", port: 22, user: "runner" }, hostKeyPin: "a".repeat(64) };

function run(rest, overrides = {}) {
  const output = [];
  const request = overrides.request ?? vi.fn(async (_profile, { operation }) => ({
    result: operation === "client_link.consents"
      ? { asks: overrides.asks ?? "terminal", consents: overrides.consents ?? [] }
      : { removed: true },
  }));
  const result = runProfileMessages(rest, {
    backend: backend(), profiles, environment: {}, isTty: true, readLine: async () => "build.example.test",
    stdout: (text) => output.push(text), request, ...overrides,
  });
  return { result, output, request };
}

const puts = (request) => request.mock.calls.filter(([, { operation }]) => operation === "client_link.consent.put");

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
    expect(shown.output.join("")).toMatch(/may message the agents this computer introduced to it\. Turned on at a terminal/);
    const prompted = run(["build-box"], { consents: [{ consent: { ...consent, grantedVia: "presence" }, holds: true }] });
    await prompted.result;
    expect(prompted.output.join("")).toMatch(/Turned on at this Mac's prompt/);
    const stale = run(["build-box"], { consents: [{ consent, holds: false }] });
    await stale.result;
    expect(stale.output.join("")).toMatch(/no longer holds: the profile now points elsewhere or pins another host key, or it was turned on at a terminal/);
    const none = run(["build-box"]);
    await none.result;
    expect(none.output.join("")).toBe("Agents on build-box can't message your agents.\n");
    const off = run(["build-box", "off"], { environment: { DURE_AGENT_ID: "agent-1" }, isTty: false });
    await off.result;
    expect(off.request.mock.calls[0][1]).toMatchObject({ operation: "client_link.consent.remove", body: { profileId: "build-box" } });
  });

  it("leaves the asking to this Mac's prompt where the backend shows one, whoever runs it", async () => {
    const readLine = vi.fn();
    const on = run(["build-box", "on", "--scope", "any"], { asks: "presence", environment: { DURE_AGENT_ID: "agent-1" }, isTty: false, readLine });
    await expect(on.result).resolves.toBe(0);
    expect(puts(on.request).map(([, call]) => call)).toEqual([{
      operation: "client_link.consent.put",
      body: { schemaVersion: 1, profileId: "build-box", scope: "any" },
      requiredCapabilities: [CLIENT_LINK_CAPABILITY],
    }]);
    expect(readLine).not.toHaveBeenCalled();
    expect(on.output.join("")).toBe(
      "Confirm on this Mac's prompt, which names the server. Nothing changes until you do.\n" +
      "Agents on build-box may now message any of your agents.\n");
  });

  it("elsewhere turns it on only for a person at a terminal who typed the host", async () => {
    const on = run(["build-box", "on", "--scope", "any"]);
    await expect(on.result).resolves.toBe(0);
    expect(puts(on.request)[0][1].body).toEqual({ schemaVersion: 1, profileId: "build-box", scope: "any", typedHost: "build.example.test" });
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
      expect(puts(refused.request)).toEqual([]);
    }
  });

  it("says why the backend took no consent", async () => {
    for (const [remote, code] of [
      ["client_link_consent_declined", "profile_messages_declined"],
      ["client_link_consent_busy", "profile_messages_busy"],
      ["client_link_consent_paused", "profile_messages_paused"],
      ["client_link_consent_unavailable", "profile_messages_unavailable"],
      ["client_link_consent_host_mismatch", "profile_messages_host_mismatch"],
    ]) {
      const request = vi.fn(async (_profile, { operation }) => {
        if (operation === "client_link.consents") return { result: { asks: "presence", consents: [] } };
        throw new BackendTransportError("backend_transport_remote_error", { details: { code: remote } });
      });
      const { result } = run(["build-box", "on"], { request });
      await expect(result).rejects.toMatchObject({ code });
    }
  });

  it("says plainly what consent doesn't stop", () => {
    expect(PROFILE_MESSAGES_HELP).toMatch(/at the system's prompt \(Touch ID or your password\), naming the\s+server's host, port and user and which of your agents it opens up; there an\s+agent can't turn messages on/);
    expect(PROFILE_MESSAGES_HELP).toMatch(/An agent that talks to the\s+backend itself can send the host too, so that only slows a hijacked local\s+agent down/);
    expect(PROFILE_MESSAGES_HELP).toMatch(/Neither way stops a program running\s+as you that changes Dure's own files/);
  });
});
