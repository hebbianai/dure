import { describe, expect, it, vi } from "vitest";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { formatSubcommandHelp } from "../cli/lib/command-help.mjs";
import { CLIENT_LINK_CAPABILITY, parseProfileMessagesArgs, runProfileMessages } from "../cli/lib/profile-messages-command.mjs";
import { PROFILES_COMMANDS } from "../cli/lib/profiles-commands-help.mjs";

const DELIVERED_AS = "Its messages reach the agents they name as untrusted text, which answers and approves nothing.";

const backend = (capabilities = [CLIENT_LINK_CAPABILITY]) => ({ profile: { id: "local", expected: { capabilities } }, transportOptions: {} });
const profiles = [{ id: "build-box", transport: { kind: "ssh", host: "build.example.test", user: "runner" } }];
const consent = { consentId: "0".repeat(32), profileId: "build-box", scope: "introduced", grantedVia: "terminal",
  grantedAtMs: Date.UTC(2026, 11, 14), destination: { host: "build.example.test", port: 22, user: "runner" }, hostKeyPin: "a".repeat(64) };

function run(rest, overrides = {}) {
  const output = [];
  const request = overrides.request ?? vi.fn(async (_profile, { operation }) => ({
    result: {
      "client_link.consents": { asks: overrides.asks ?? "terminal", consents: overrides.consents ?? [] },
      "client_link.consent.ask": { askId: "a".repeat(32), code: "0377" },
      "client_link.consent.wait": { consent: { ...consent, grantedVia: "presence" }, othersDropped: false },
    }[operation] ?? { removed: true },
  }));
  const result = runProfileMessages(rest, {
    backend: backend(), profiles, environment: {}, isTty: true, readLine: async () => "build.example.test",
    stdout: (text) => output.push(text), platform: "linux", ...overrides, request,
  });
  return { result, output, request };
}

const puts = (request) => request.mock.calls.filter(([, { operation }]) => operation === "client_link.consent.put");
const sent = (request) => request.mock.calls.map(([, call]) => call);
const NO_PROMPT = "No prompt was opened by this command; cancel any prompt on this Mac's screen.";

/** A backend that asks at its prompt and refuses `operation` with `code`. */
function refusing(operation, code) {
  return vi.fn(async (_profile, call) => {
    if (call.operation === "client_link.consents") return { result: { asks: "presence", consents: [] } };
    if (call.operation === "client_link.consent.ask" && operation !== call.operation) {
      return { result: { askId: "a".repeat(32), code: "0377" } };
    }
    throw new BackendTransportError("backend_transport_remote_error", { details: { code } });
  });
}

describe("dure profiles messages", () => {
  it("reads its words", () => {
    expect(parseProfileMessagesArgs(["build-box"])).toEqual({ profileId: "build-box", action: "show", scope: "introduced" });
    expect(parseProfileMessagesArgs(["build-box", "on", "--scope", "any"])).toEqual({ profileId: "build-box", action: "on", scope: "any" });
    expect(parseProfileMessagesArgs(["--reset"])).toEqual({ action: "reset" });
    for (const bad of [[], ["build-box", "maybe"], ["build-box", "off", "--scope", "any"], ["build-box", "on", "--scope", "all"],
      ["--reset", "build-box"], ["build-box", "--reset"]]) {
      expect(() => parseProfileMessagesArgs(bad), bad.join(" ")).toThrow(/Usage/);
    }
  });

  it("drops every consent and relay with --reset, and says what it did (#2202)", async () => {
    for (const [removed, said] of [
      [true, "Every consent to messages and every relay is dropped, and the record of removed backend profiles starts " +
        "again. Give each one again with dure profiles messages <ID> on.\n"],
      [false, "No consent to messages or relay was kept. The record of removed backend profiles starts again.\n"],
    ]) {
      const reset = run(["--reset"], { request: vi.fn(async () => ({ result: { removed } })) });
      await expect(reset.result).resolves.toBe(0);
      expect(sent(reset.request)).toEqual([{
        operation: "client_link.consents.reset", body: { schemaVersion: 1 }, requiredCapabilities: [CLIENT_LINK_CAPABILITY],
      }]);
      expect(reset.output).toEqual([`${said}This computer also forgot which of its agents were introduced to each ` +
        "backend: consent for those alone reaches an agent again once it starts a Run or sends a message there.\n"]);
    }
  });

  it("says when its record of removed profiles holds every consent back, and names the repair (#2202)", async () => {
    const shown = run(["build-box"], { consents: [{ consent, holds: false, lapsed: "removals_unreadable" }] });
    await shown.result;
    expect(shown.output.join("")).toBe(
      "Consent to messages from agents on build-box for the agents this computer introduced to it was given at a " +
      `terminal on ${new Date(consent.grantedAtMs).toISOString()}, but no longer holds: this computer's backend can't ` +
      "read its record of removed backend profiles, so no consent holds. Run dure profiles messages --reset to drop " +
      "every consent and relay and start that record again, then give it again.\n");
    const unwritable = run(["build-box", "off"], { request: vi.fn(async () => {
      throw new BackendTransportError("backend_transport_remote_error", { details: { code: "client_link_removals_unwritable" } });
    }) });
    await expect(unwritable.result).rejects.toMatchObject({ code: "profile_messages_removals_unwritable",
      message: expect.stringMatching(/^This computer's backend changed the consents but couldn't update its record/) });
  });

  it("says whether a consent holds, what its link does, that messages arrive as untrusted text, and withdraws it from anywhere", async () => {
    const shown = run(["build-box"], { consents: [{ consent, holds: true }] });
    await shown.result;
    expect(shown.output.join("")).toBe(
      "Consent to messages from agents on build-box for the agents this computer introduced to it, given at a " +
      `terminal on ${new Date(consent.grantedAtMs).toISOString()}. Not linked yet. ${DELIVERED_AS}\n`);
    const linked = run(["build-box"], { consents: [{ consent, holds: true,
      link: { phase: "reading", lastReadAtMs: Date.UTC(2026, 11, 14, 1), delivered: 1, notDelivered: 2, held: 0,
        failuresInARow: 0 } }] });
    await linked.result;
    expect(linked.output.join("")).toContain("Linked: last read 2026-12-14T01:00:00.000Z; since the link began, " +
      `1 message delivered, 2 messages not (no agent it names here that this consent opens up), 0 waiting. ${DELIVERED_AS}`);
    const now = Date.now();
    const clock = vi.spyOn(Date, "now").mockReturnValue(now);
    const held = run(["build-box"], { consents: [{ consent, holds: true,
      link: { phase: "reading", lastReadAtMs: Date.UTC(2026, 11, 14, 1), delivered: 0, notDelivered: 0, held: 21,
        failuresInARow: 0, waiting: [
          { agentId: "agent-0123456789abcdef0123456789abcdef", name: "lead", count: 17, oldestSentAtMs: now - 12 * 60_000 },
          { agentId: "claude-7", on: "gpu-box", count: 2, oldestSentAtMs: now - 90_000 },
          { name: "starting-1", count: 1, oldestSentAtMs: now },
          { name: `agent-970661a0${"1".repeat(24)}`, count: 1, oldestSentAtMs: now },
        ] } }] });
    await held.result;
    clock.mockRestore();
    expect(held.output.join("")).toContain("21 waiting. Waiting for lead (17, the oldest sent 12m ago), " +
      `claude-7 on gpu-box (2, the oldest sent 1m ago), starting-1 (1, the oldest sent 0s ago), 970661a0 (1, the oldest sent 0s ago). ${DELIVERED_AS}`);
    const parked = run(["build-box"], { consents: [{ consent, holds: true,
      link: { phase: "parked", lastFailure: "stale", failuresInARow: 1, delivered: 0, notDelivered: 0, held: 0 } }] });
    await parked.result;
    expect(parked.output.join("")).toMatch(/Not linked: that backend didn't match its profile; if it was updated since the profile was added, add the profile again\. It tries again in a few minutes, or when a consent changes\./);
    const denied = run(["build-box"], { consents: [{ consent, holds: true,
      link: { phase: "parked", lastFailure: "unreachable", loginDenied: true, failuresInARow: 9, delivered: 0, notDelivered: 0, held: 0 } }] });
    await denied.result;
    expect(denied.output.join("")).toContain("Not linked: that server accepted none of this computer's SSH keys. It tries again within an hour, or at once when a key or this Host changes.");
    expect(denied.output.join("")).not.toContain("in a few minutes");
    const retrying = run(["build-box"], { consents: [{ consent, holds: true,
      link: { phase: "retrying", lastFailure: "unreachable", failuresInARow: 3, delivered: 0, notDelivered: 0, held: 0 } }] });
    await retrying.result;
    expect(retrying.output.join("")).toMatch(/Not linked now: that backend couldn't be reached \(3 in a row\)\. It tries again by itself\./);
    const prompted = run(["build-box"], { consents: [{ consent: { ...consent, grantedVia: "presence" }, holds: true }] });
    await prompted.result;
    expect(prompted.output.join("")).toMatch(/given at this Mac's prompt/);
    const stale = run(["build-box"], { consents: [{ consent, holds: false }] });
    await stale.result;
    // From a backend that doesn't say why: every cause.
    expect(stale.output.join("")).toMatch(/no\s+longer holds: the profile now points elsewhere or pins another host key, it was given at a terminal and this Mac takes consent only at its prompt, or this computer's backend can't confirm it gave it\./);
    // From one that does: that cause alone.
    const moved = run(["build-box"], { consents: [{ consent, holds: false, lapsed: "moved" }] });
    await moved.result;
    expect(moved.output.join("")).toMatch(/no\s+longer holds: the profile now points elsewhere or pins another host key\. Give it again/);
    const fromTerminal = run(["build-box"], { consents: [{ consent, holds: false, lapsed: "terminal" }] });
    await fromTerminal.result;
    expect(fromTerminal.output.join("")).toMatch(/no\s+longer holds: it was given at a terminal, and this Mac takes consent only at its prompt\. Give/);
    const none = run(["build-box"]);
    await none.result;
    expect(none.output.join("")).toBe("No consent to messages from agents on build-box.\n");
    const off = run(["build-box", "off"], { environment: { DURE_AGENT_ID: "agent-1" }, isTty: false });
    await off.result;
    expect(off.output.join("")).toBe("No consent to messages from agents on build-box.\n");
    expect(off.request.mock.calls[0][1]).toMatchObject({ operation: "client_link.consent.remove", body: { profileId: "build-box" } });
  });

  it("names the other profiles of one backend, whose messages are on or off together (#2498)", async () => {
    const consents = [{ consent, holds: true, alsoFor: ["build-box-lan"] }];
    const said = async (rest, overrides) => {
      const ran = run(rest, overrides);
      await ran.result;
      return ran.output.join("");
    };
    const given = await said(["build-box"], { consents: [{ consent, holds: true }] });
    expect(await said(["build-box"], { consents })).toBe(
      `${given}Turning them off on build-box also turns them off on build-box-lan, which reaches the same backend.\n`);
    expect(await said(["build-box-lan"], { consents })).toBe(
      "Messages from agents on build-box-lan are on through build-box.\n" +
      `Turning them off on build-box-lan also turns them off on build-box, which reaches the same backend.\n${given}`);
    // Three profiles of one backend, two of them with consent: every one is named.
    const vpn = { ...consents[0], alsoFor: ["build-box-lan", "build-box-vpn"] };
    const both = [vpn, { consent: { ...consent, profileId: "build-box-vpn" }, holds: true, alsoFor: ["build-box", "build-box-lan"] }];
    expect(await said(["build-box-lan"], { consents: [vpn] })).toContain(
      "also turns them off on build-box and build-box-vpn, which reach the same backend.");
    expect(await said(["build-box-lan"], { consents: both })).toMatch(
      /^Messages from agents on build-box-lan are on through build-box and build-box-vpn\.\n[^]*Consent to messages from agents on build-box for[^]*Consent to messages from agents on build-box-vpn for/);
    // Its own consent lapsed: the other's is the one that counts.
    const lapsed = { consent: { ...consent, profileId: "build-box-lan" }, holds: false, lapsed: "moved" };
    expect(await said(["build-box-lan"], { consents: [lapsed, ...consents] })).toMatch(/^Messages .* are on through build-box\.\n/);
    expect(await said(["gpu-box"], { consents })).toBe("No consent to messages from agents on gpu-box.\n");
    const removed = (alsoFor) => ({ request: vi.fn(async () => ({ result: { removed: true, othersStopped: false, alsoFor } })) });
    expect(await said(["build-box-lan", "off"], removed(["build-box"]))).toBe(
      "No consent to messages from agents on build-box-lan, nor on build-box: they are on or off together.\n");
    expect(await said(["build-box-lan", "off"], removed(["build-box", "build-box-vpn"]))).toBe(
      "No consent to messages from agents on build-box-lan, nor on build-box and build-box-vpn: they are on or off together.\n");
  });

  it("names the profile a second consent is refused for (#2498)", async () => {
    const on = run(["build-box", "on"], { request: vi.fn(async (_profile, { operation }) => {
      if (operation === "client_link.consents") return { result: { asks: "terminal", consents: [] } };
      throw new BackendTransportError("backend_transport_remote_error",
        { details: { code: "client_link_consent_same_backend", throughProfileId: "build-box-lan" } });
    }) });
    await expect(on.result).rejects.toMatchObject({ code: "profile_messages_same_backend",
      message: "Messages from the backend build-box reaches are on through build-box-lan. Turn them off there first: " +
        "dure profiles messages build-box-lan off. Nothing was changed." });
  });

  it("leaves the asking to this Mac's prompt, and shows the backend's code once the prompt is showing", async () => {
    const readLine = vi.fn();
    const on = run(["build-box", "on", "--scope", "any"], {
      asks: "presence", environment: { DURE_AGENT_ID: "agent-1" }, isTty: false, readLine,
    });
    await expect(on.result).resolves.toBe(0);
    expect(sent(on.request).slice(1)).toEqual([
      { operation: "client_link.consent.ask", body: { schemaVersion: 1, profileId: "build-box", scope: "any" },
        requiredCapabilities: [CLIENT_LINK_CAPABILITY] },
      { operation: "client_link.consent.wait", body: { schemaVersion: 1, askId: "a".repeat(32) },
        requiredCapabilities: [CLIENT_LINK_CAPABILITY] },
    ]);
    expect(readLine).not.toHaveBeenCalled();
    expect(on.output.join("")).toBe(
      "This command's code: 0377\n" +
      "Confirm this Mac's prompt only if it shows code 0377, and cancel any other. " +
      "Nothing changes until you confirm.\n" +
      "Consent to messages from agents on build-box for any of your agents is recorded. " +
      `${DELIVERED_AS}\n`);
  });

  it("elsewhere turns it on only for a person at a terminal who typed the host", async () => {
    const on = run(["build-box", "on", "--scope", "any"]);
    await expect(on.result).resolves.toBe(0);
    expect(puts(on.request)[0][1].body).toEqual({ schemaVersion: 1, profileId: "build-box", scope: "any", typedHost: "build.example.test" });
    expect(on.output.join("")).toBe(
      "Consent to messages from agents on build-box for any of your agents is recorded. " +
      `${DELIVERED_AS}\n`);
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

  it("says why the backend took no consent, for every refusal it has", async () => {
    for (const [remote, code] of [
      ["client_link_consent_busy", "profile_messages_busy"],
      ["client_link_consent_paused", "profile_messages_paused"],
      ["client_link_consent_unavailable", "profile_messages_unavailable"],
      ["client_link_profile_not_remote", "profile_messages_not_remote"],
      ["client_link_profile_unavailable", "profile_messages_profile_unavailable"],
      ["client_link_request_invalid", "profile_messages_request_invalid"],
      ["client_link_store_failed", "profile_messages_store_failed"],
      ["client_link_key_unavailable", "profile_messages_key_unavailable"],
      ["client_link_removals_unreadable", "profile_messages_removals_unreadable"],
      ["backend_operation_unsupported", "profile_messages_refused"],
    ]) {
      // Refused before any prompt showed: no code, and nothing to confirm.
      const early = run(["build-box", "on"], { request: refusing("client_link.consent.ask", remote) });
      await expect(early.result).rejects.toMatchObject({ code });
      await expect(early.result).rejects.toThrow(new RegExp(`Nothing was changed\\. ${NO_PROMPT.replace(/[.;']/g, "\\$&")}$`));
      expect(early.output).toEqual([]);
      // At a terminal, put's refusals.
      const terminal = run(["build-box", "on"], { request: vi.fn(async (_profile, { operation }) => {
        if (operation === "client_link.consents") return { result: { asks: "terminal", consents: [] } };
        throw new BackendTransportError("backend_transport_remote_error", { details: { code: remote } });
      }) });
      await expect(terminal.result).rejects.toMatchObject({ code });
      await expect(terminal.result).rejects.toThrow(/Nothing was changed\.$/);
    }
    const unknown = vi.fn(async () => {
      throw new BackendTransportError("backend_transport_remote_error", { details: { code: "backend_operation_unsupported" } });
    });
    await expect(run(["build-box"], { request: unknown }).result).rejects
      .toThrow("This computer's backend refused it (backend_operation_unsupported). Nothing was changed.");
  });

  it("after the prompt showed, says what the person answered, or that the prompt may still be open", async () => {
    const unknown = "The prompt with code 0377 may still be open: confirming it records the consent, and cancelling " +
      "it changes nothing. See the result with dure profiles messages build-box.";
    for (const [remote, code, message] of [
      ["client_link_consent_declined", "profile_messages_declined", "You didn't confirm on this Mac's prompt. Nothing was changed."],
      ["client_link_consent_unavailable", "profile_messages_unavailable", /^This Mac can't show its confirmation prompt now/],
      ["client_link_ask_unknown", "profile_messages_outcome_unknown", unknown],
      ["backend_busy", "profile_messages_outcome_unknown", unknown],
    ]) {
      const late = run(["build-box", "on"], { request: refusing("client_link.consent.wait", remote) });
      await expect(late.result).rejects.toMatchObject({ code, message });
      expect(late.output.join("")).toMatch(/^This command's code: 0377\n/);
    }
    const lost = run(["build-box", "on"], { request: vi.fn(async (_profile, { operation }) => {
      if (operation === "client_link.consents") return { result: { asks: "presence", consents: [] } };
      if (operation === "client_link.consent.ask") return { result: { askId: "a".repeat(32), code: "0377" } };
      throw new BackendTransportError("backend_transport_unavailable");
    }) });
    await expect(lost.result).rejects.toMatchObject({ code: "profile_messages_outcome_unknown", message: unknown });
  });

  it("says plainly when a new key left no consent holding", async () => {
    const dropped = "This computer's backend replaced its consent key and couldn't keep the consents under the new one: " +
      "your consents no longer hold. Give them again.";
    const atTerminal = run(["build-box", "on"], { request: vi.fn(async (_profile, { operation }) => {
      if (operation === "client_link.consents") return { result: { asks: "terminal", consents: [] } };
      throw new BackendTransportError("backend_transport_remote_error", { details: { code: "client_link_consents_dropped" } });
    }) });
    await expect(atTerminal.result).rejects.toMatchObject({ code: "profile_messages_consents_dropped", message: dropped });
    const afterPrompt = run(["build-box", "on"], { request: refusing("client_link.consent.wait", "client_link_consents_dropped") });
    await expect(afterPrompt.result).rejects.toMatchObject({ code: "profile_messages_consents_dropped", message: dropped });
    const withdrawn = run(["build-box", "off"], { request: vi.fn(async () => ({ result: { removed: true, othersStopped: true } })) });
    await withdrawn.result;
    expect(withdrawn.output.join("")).toBe("Withdrawn. Your other consents no longer hold; give them again once this " +
      "computer's backend can read its consent key.\n");
    const restarted = run(["build-box", "on"], { request: vi.fn(async (_profile, { operation }) => ({
      result: operation === "client_link.consents" ? { asks: "terminal", consents: [] } : { consent, othersDropped: true },
    })) });
    await restarted.result;
    expect(restarted.output.join("")).toMatch(/is recorded\. Its messages reach the agents they name as untrusted text, which answers and approves nothing\.\nYour other consents were dropped; give them again\.\n$/);
    const unkeyed = run(["build-box"], { request: vi.fn(async () => ({
      result: { asks: "terminal", keyUsable: false, consents: [{ consent, holds: false }] },
    })) });
    await unkeyed.result;
    expect(unkeyed.output.join("")).toMatch(/no\s+longer holds: this computer's backend has no consent key it can use now, so no consent holds\./);
  });

  it("says a prompt declined at once closed, not that none opened", async () => {
    const instant = run(["build-box", "on"], { request: refusing("client_link.consent.ask", "client_link_consent_declined") });
    await expect(instant.result).rejects.toMatchObject({
      code: "profile_messages_declined", message: "This Mac's prompt closed at once without a pass. Nothing was changed.",
    });
    expect(instant.output).toEqual([]);
  });

  it("on a Mac, a failure before asking says no prompt was opened", async () => {
    const failing = () => vi.fn(async () => {
      throw new BackendTransportError("backend_transport_unavailable");
    });
    const mac = run(["build-box", "on"], { platform: "darwin", request: failing() });
    await expect(mac.result).rejects.toThrow(new RegExp(`${NO_PROMPT.replace(/[.;']/g, "\\$&")}$`));
    const linux = run(["build-box", "on"], { platform: "linux", request: failing() });
    await expect(linux.result).rejects.not.toThrow(/No prompt was opened/);
  });

  it("never shows a code for a prompt this command didn't open", async () => {
    const busy = run(["build-box", "on"], { request: refusing("client_link.consent.ask", "client_link_consent_busy") });
    await expect(busy.result).rejects.toThrow(
      `This Mac's prompt is already open for another request. Nothing was changed. ${NO_PROMPT}`);
    expect(busy.output).toEqual([]);
    const unreachable = run(["build-box", "on"], { request: vi.fn(async (_profile, { operation }) => {
      if (operation === "client_link.consents") return { result: { asks: "presence", consents: [] } };
      throw new BackendTransportError("backend_transport_unavailable");
    }) });
    await expect(unreachable.result).rejects.toThrow(new RegExp(`${NO_PROMPT.replace(/[.;']/g, "\\$&")}$`));
    expect(unreachable.output).toEqual([]);
    const garbled = run(["build-box", "on"], { request: vi.fn(async (_profile, { operation }) => ({
      result: operation === "client_link.consents" ? { asks: "presence", consents: [] } : { askId: "a".repeat(32), code: "12" },
    })) });
    await expect(garbled.result).rejects.toMatchObject({ code: "profile_messages_request_invalid" });
    expect(garbled.output).toEqual([]);
  });

  it("says plainly what consent doesn't stop, how messages arrive, and how fast", () => {
    const help = formatSubcommandHelp(PROFILES_COMMANDS, "messages").replace(/\s+/g, " ");
    for (const sentence of [
      "While it holds, this computer's backend reads the messages left for it there and puts each in the inbox of the " +
        "agent it names, as untrusted text from that backend's agent: it answers and approves nothing.",
      "A Chat agent gets one only in a turn of its own, once no question or approval waits for an answer.",
      "That backend may deliver 20 messages at once, then one every 5 seconds and 500 a day; each of your agents gets " +
        "at most 6 a minute and 120 an hour from it. What comes faster waits its turn, and is not lost.",
      "at the system's prompt (Touch ID or your password), naming the server's host, port and user, which of " +
        "your agents it opens up, and a code this command shows you once the prompt is showing. Confirm only a " +
        "prompt with that code.",
      "There an agent can't give consent through Dure's API or CLI, and with nobody logged in at the screen nobody can.",
      "An agent that talks to the backend itself can send the host too, so that only slows a hijacked local agent down.",
      "Neither way stops a program running as you that rewrites Dure's own files, reads its key file, or replaces " +
        "its keychain item.",
    ]) {
      expect(help).toContain(sentence);
    }
  });
});

describe("dure profiles messages <A> relay <B>", () => {
  const twoProfiles = [...profiles, { id: "gpu-box", transport: { kind: "ssh", host: "gpu.example.test", user: "dev" } }];
  const relay = { consentId: "1".repeat(32), grantedVia: "terminal", grantedAtMs: Date.UTC(2026, 11, 15),
    from: { profileId: "build-box" }, to: { profileId: "gpu-box" } };
  const relayRun = (rest, overrides = {}) => {
    const output = [];
    const request = overrides.request ?? vi.fn(async (_profile, { operation }) => ({
      result: {
        "client_link.consents": { asks: overrides.asks ?? "terminal", consents: overrides.consents ?? [],
          relays: overrides.relays ?? [] },
        "client_link.relay.ask": { askId: "a".repeat(32), code: "0377" },
        "client_link.consent.wait": { relay: { ...relay, grantedVia: "presence" }, othersDropped: false },
        "client_link.relay.put": { relay, othersDropped: false },
      }[operation] ?? { removed: true, othersStopped: false },
    }));
    const result = runProfileMessages(rest, {
      backend: backend(), profiles: twoProfiles, environment: {}, isTty: true, readLine: async () => "gpu.example.test",
      stdout: (text) => output.push(text), platform: "linux", ...overrides, request,
    });
    return { result, output, request };
  };

  it("reads its words", () => {
    expect(parseProfileMessagesArgs(["build-box", "relay", "gpu-box"])).toEqual({ profileId: "build-box", action: "show", relayTo: "gpu-box" });
    expect(parseProfileMessagesArgs(["build-box", "relay", "gpu-box", "on"])).toEqual({ profileId: "build-box", action: "on", relayTo: "gpu-box" });
    for (const bad of [["build-box", "relay"], ["build-box", "relay", "build-box"], ["build-box", "relay", "gpu-box", "maybe"],
      ["build-box", "relay", "gpu-box", "on", "--scope", "any"], ["build-box", "relay", "--scope"]]) {
      expect(() => parseProfileMessagesArgs(bad), bad.join(" ")).toThrow(/Usage/);
    }
  });

  it("elsewhere gives it only for a person at a terminal who typed the host written into", async () => {
    const on = relayRun(["build-box", "relay", "gpu-box", "on"], { readLine: vi.fn(async () => "gpu.example.test") });
    await expect(on.result).resolves.toBe(0);
    const put = on.request.mock.calls.find(([, { operation }]) => operation === "client_link.relay.put");
    expect(put[1].body).toEqual({ schemaVersion: 1, fromProfileId: "build-box", toProfileId: "gpu-box", typedHost: "gpu.example.test" });
    expect(on.output.join("")).toBe("Consent to messages from agents on build-box to agents on gpu-box through this computer is " +
      "recorded. Each reaches the agent it names there as untrusted text, which answers and approves nothing.\n");
    for (const [overrides, code] of [
      [{ environment: { DURE_AGENT_ID: "agent-1" } }, "profile_messages_inside_agent"],
      [{ isTty: false }, "profile_messages_not_interactive"],
      // The host of the backend messages come from isn't the one asked for.
      [{ readLine: async () => "build.example.test" }, "profile_messages_host_mismatch"],
    ]) {
      const refused = relayRun(["build-box", "relay", "gpu-box", "on"], overrides);
      await expect(refused.result).rejects.toMatchObject({ code });
      expect(refused.request.mock.calls.some(([, { operation }]) => operation === "client_link.relay.put")).toBe(false);
    }
  });

  it("on a Mac asks at the prompt for the relay, and shows the backend's code", async () => {
    const on = relayRun(["build-box", "relay", "gpu-box", "on"], { asks: "presence", platform: "darwin" });
    await expect(on.result).resolves.toBe(0);
    expect(sent(on.request).map((call) => call.operation)).toEqual(["client_link.consents", "client_link.relay.ask", "client_link.consent.wait"]);
    expect(sent(on.request)[1].body).toEqual({ schemaVersion: 1, fromProfileId: "build-box", toProfileId: "gpu-box" });
    expect(on.output[0]).toMatch(/This command's code: 0377/);
  });

  it("says whether it holds, and withdraws it from anywhere", async () => {
    const none = relayRun(["build-box", "relay", "gpu-box"]);
    await none.result;
    expect(none.output.join("")).toBe("No consent to messages from agents on build-box to agents on gpu-box through this computer.\n");
    const holding = relayRun(["build-box", "relay", "gpu-box"], { relays: [{ relay, holds: true }] });
    await holding.result;
    expect(holding.output.join("")).toMatch(/^Consent to messages from agents on build-box to agents on gpu-box through this computer, given at a terminal on 2026-12-15/);
    const stale = relayRun(["build-box", "relay", "gpu-box"], { relays: [{ relay, holds: false }] });
    await stale.result;
    expect(stale.output.join("")).toMatch(/but no longer holds: .*Give it again with dure profiles messages build-box relay gpu-box on\./);
    const off = relayRun(["build-box", "relay", "gpu-box", "off"], { environment: { DURE_AGENT_ID: "agent-1" }, isTty: false });
    await expect(off.result).resolves.toBe(0);
    expect(sent(off.request).at(-1)).toMatchObject({ operation: "client_link.relay.remove",
      body: { schemaVersion: 1, fromProfileId: "build-box", toProfileId: "gpu-box" } });
    expect(off.output.join("")).toBe("Withdrawn: agents on build-box no longer message agents on gpu-box through this computer.\n");
  });

  it("shows the relay given for other profiles of the same two backends, by their names (#2498)", async () => {
    const on = (profileId, alsoFor) => ({ consent: { ...consent, profileId }, holds: true, alsoFor });
    const consents = [on("build-box", ["build-box-lan"]), on("gpu-box", ["gpu-box-lan"])];
    const shown = async (from, to, relays) => {
      const ran = relayRun([from, "relay", to], { consents, relays });
      await ran.result;
      return ran.output.join("");
    };
    const given = /^Consent to messages from agents on build-box to agents on gpu-box through this computer, given/;
    expect(await shown("build-box-lan", "gpu-box-lan", [{ relay, holds: true }])).toMatch(given);
    // One that holds comes before one that lapsed for exactly these two.
    const lapsed = { relay: { ...relay, from: { profileId: "build-box-lan" } }, holds: false };
    expect(await shown("build-box-lan", "gpu-box", [lapsed, { relay, holds: true }])).toMatch(given);
    expect(await shown("gpu-box", "build-box", [{ relay, holds: true }])).toMatch(/^No consent to messages from agents on gpu-box/);
  });

  it("names the profiles a relay is given for, where messages are on through others (#2498)", async () => {
    const on = (profileId, alsoFor) => ({ consent: { ...consent, profileId }, holds: true, alsoFor });
    const ran = relayRun(["build-box", "relay", "gpu-box-lan", "on"],
      { consents: [on("build-box", []), on("gpu-box", ["gpu-box-lan"])] });
    await expect(ran.result).rejects.toMatchObject({ code: "profile_messages_relay_other_profile",
      message: "Messages from these backends are on through build-box and gpu-box, so the relay is given for those: " +
        "dure profiles messages build-box relay gpu-box on. Nothing was changed." });
    expect(sent(ran.request)).toHaveLength(1);
  });

  it("says why the backend gave no relay", async () => {
    for (const [remote, code, words] of [
      ["client_link_relay_needs_consents", "profile_messages_relay_needs_consents", /turn them on for build-box and gpu-box first/],
      ["client_link_relay_same_backend", "profile_messages_relay_same_backend", /reach one backend/],
      ["client_link_consent_same_backend", "profile_messages_same_backend", /Turn them off there first/],
      ["client_link_relay_words_too_long", "profile_messages_relay_words_too_long", /too long for this Mac's prompt/],
    ]) {
      const request = vi.fn(async (_profile, { operation }) => {
        if (operation === "client_link.consents") return { result: { asks: "terminal", consents: [] } };
        throw new BackendTransportError("backend_transport_remote_error", { details: { code: remote } });
      });
      const refused = relayRun(["build-box", "relay", "gpu-box", "on"], { request });
      await expect(refused.result).rejects.toMatchObject({ code, message: expect.stringMatching(words) });
    }
  });
});
