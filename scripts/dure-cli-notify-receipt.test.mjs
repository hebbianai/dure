import { spawnSync } from "node:child_process";
import { describe, expect, it } from "vitest";
import { runNotifyCommand } from "../cli/lib/notify-command.mjs";
import { describeNotifyReceipt } from "../cli/lib/notify-receipt-words.mjs";

const builder = { id: "agent-1", name: "Builder" };
const kept = { organizationId: "org-1", conversation: "cnv-1", seq: 9 };
const notSent = (reason) => ({ status: "not_sent", reason });
const OTHER_PHONES = "Whether a phone paired with the person's computer alerts is decided on that computer, not on this host.";

/** The receipt's line for a command's message, shown or not, on a host with
 *  a Dure app of its own. */
const parts = (desktop, phone) => describeNotifyReceipt(
  { status: desktop.status === "shown" || phone.status === "queued" ? "delivered" : "not_delivered", agent: null, desktop, phone },
  { appHere: true },
).replace(/^(Delivered|Sent|Not delivered) from a command: /u, "");

describe("the dure notify receipt in words (#2943)", () => {
  it.each([
    [{ status: "shown" }, { status: "queued" }, "desktop shown, phone queued."],
    [{ status: "shown" }, notSent("no_phone"),
      "desktop shown, phone not alerted (no phone paired with this host gets messages)."],
    [{ status: "shown" }, notSent("off"), "desktop shown, phone not alerted (these notifications are off in Settings)."],
    [{ status: "shown" }, notSent("no_push_service"),
      "desktop shown, phone not alerted (this host has no push service it can use)."],
    [{ status: "shown" }, notSent("not_registered"),
      "desktop shown, phone not alerted (no paired phone is registered with the push service yet)."],
    // A command's message that only the app took.
    [{ status: "shown" }, notSent("no_agent"), "desktop shown, phone not alerted (the sender is not an agent a phone can list)."],
    [{ status: "shown" }, notSent("unsupported"),
      "desktop shown, phone not alerted (only this host's Dure backend alerts phones, and it did not take the message)."],
    [notSent("no_app"), { status: "queued" }, "desktop not shown (no Dure app is connected to this host), phone queued."],
    [notSent("visible"), { status: "queued" }, "desktop not shown (the person already has it in view), phone queued."],
    [notSent("throttled"), { status: "queued" },
      "desktop not shown (another notification was shown just before), phone queued."],
    [notSent("no_agent"), { status: "queued" }, "desktop not shown (the app does not know this agent), phone queued."],
    [{ status: "disabled" }, { status: "queued" }, "desktop not shown (these notifications are off in Settings), phone queued."],
    [{ status: "permission_denied", reason: "permission-denied" }, { status: "queued" },
      "desktop not shown (the system does not let Dure show notifications), phone queued."],
    [{ status: "failed", reason: "dispatch-failed" }, { status: "queued" },
      "desktop not shown (the app could not show it), phone queued."],
    [{ status: "unconfirmed", reason: "no_answer" }, notSent("off"),
      "desktop unconfirmed (the app was told and has not said whether it showed it), "
      + "phone not alerted (these notifications are off in Settings). It may have been shown: don't send it again."],
  ])("says what %j and %j came to, and why", (desktop, phone, words) => {
    expect(parts(desktop, phone)).toBe(words);
  });

  it("holds back no message that Dure should have kept and didn't", () => {
    const lost = { status: "not_delivered", alerted: false, agent: builder, kept: null, notKept: "store_unavailable",
      desktop: { status: "unconfirmed", reason: "no_answer" }, phone: notSent("off") };
    expect(describeNotifyReceipt(lost, { appHere: true })).not.toContain("don't send it again");
    // A command's message is never kept: an app that took it may have shown it.
    expect(describeNotifyReceipt({ ...lost, agent: null, notKept: "not_an_agent" }, { appHere: true }))
      .toContain("It may have been shown: don't send it again.");
    // Shown or queued somewhere: nothing to hold back.
    expect(describeNotifyReceipt({ ...lost, status: "delivered", agent: null, notKept: "not_an_agent", phone: { status: "queued" } },
      { appHere: true })).not.toContain("don't send it again");
  });

  it.each([
    ["muted", "the person muted this agent"],
    ["rate_limited", "rate limited"],
    ["computer_limit", "this computer's notification limits held it back"],
    ["not_kept", "a notification would show only part of it"],
  ])("says once why neither part alerted (%s)", (reason, why) => {
    expect(parts(notSent(reason), notSent(reason))).toBe(`desktop not shown and phone not alerted (${why}).`);
  });

  it("says once that the person has these notifications off, which holds both parts", () => {
    expect(parts({ status: "disabled" }, notSent("off")))
      .toBe("desktop not shown and phone not alerted (these notifications are off in Settings).");
  });

  it("keeps the code of a status or reason it has no words for", () => {
    expect(parts(notSent("some_new_reason"), notSent("other_new_reason")))
      .toBe("desktop not shown (some_new_reason), phone not alerted (other_new_reason).");
    expect(parts({ status: "seen_later" }, { status: "held_back", reason: "constructor" }))
      .toBe("desktop seen later, phone held back (constructor).");
  });

  it("says whose phones the person's computer alerts, on a host with no Dure app of its own", () => {
    const shown = { status: "delivered", alerted: true, kept, agent: builder,
      desktop: { status: "shown" }, phone: notSent("no_phone") };
    const said = "Kept for the person and delivered from Builder: desktop shown, "
      + "phone not alerted (no phone paired with this host gets messages).";
    // The app that showed it runs on the person's computer.
    expect(describeNotifyReceipt(shown, { appHere: false })).toBe(`${said} ${OTHER_PHONES}\nThis is message 9.`);
    // This host is that computer: its phone part is the whole of it.
    expect(describeNotifyReceipt(shown, { appHere: true })).toBe(`${said}\nThis is message 9.`);
    // The person has it in view there, or the app has not answered yet.
    for (const desktop of [notSent("visible"), { status: "unconfirmed", reason: "no_answer" }]) {
      expect(describeNotifyReceipt({ ...shown, status: "kept", alerted: false, desktop }, { appHere: false }))
        .toContain(OTHER_PHONES);
    }
    // No app took it, so no other computer has it to hand on.
    const alone = { ...shown, status: "kept", alerted: false, desktop: notSent("no_app") };
    expect(describeNotifyReceipt(alone, { appHere: false })).toBe("Kept for the person from Builder, with no notification: "
      + "desktop not shown (no Dure app is connected to this host), "
      + "phone not alerted (no phone paired with this host gets messages)."
      + " The person reads it in your conversation: don't send it again.\nThis is message 9.");
    // This host alerted a phone of its own.
    expect(describeNotifyReceipt({ ...shown, phone: { status: "queued" } }, { appHere: false })).not.toContain(OTHER_PHONES);
    // A command's message is handed on as an agent's is (#1297).
    expect(describeNotifyReceipt({ ...shown, kept: undefined, agent: null }, { appHere: false })).toBe(
      `Delivered from a command: desktop shown, phone not alerted (no phone paired with this host gets messages). ${OTHER_PHONES}`);
    expect(describeNotifyReceipt({ ...shown, kept: undefined, agent: null }, { appHere: true })).not.toContain(OTHER_PHONES);
  });

  it("says it after a Work summary's parts too", () => {
    const summary = { status: "kept", kept, agent: builder, alerted: false,
      desktop: { status: "shown" }, phone: notSent("no_phone"),
      summary: { count: 2, atMs: Date.parse("2026-12-21T13:10:00Z"), pending: false } };
    expect(describeNotifyReceipt(summary, { appHere: false })).toBe(
      "Kept for the person from Builder. Alert bundled in the Work summary at 13:10:00 UTC. "
      + `Desktop shown, phone not alerted (no phone paired with this host gets messages). ${OTHER_PHONES}\nThis is message 9.`);
  });
});

describe("dure notify on a host with and without a Dure app (#2943)", () => {
  const receipt = { schemaVersion: 1, status: "delivered", alerted: true, notice: "cnv-1:9", kept, agent: builder,
    desktop: { status: "shown" }, phone: notSent("no_phone") };
  const notify = async (args, descriptor) => {
    let stdout = "";
    const code = await runNotifyCommand(args, {
      loadDescriptor: () => descriptor,
      loadBackend: async () => ({ profile: { id: "local", expected: { capabilities: ["phone_hub.v1"] } }, transportOptions: {} }),
      environment: { DURE_AGENT_ID: "agent-1" },
      stdout: (text) => { stdout += text; },
      stderr: () => {},
      requestBackend: async () => ({ result: receipt }),
    });
    return { code, stdout };
  };

  it("names the person's computer only where no Dure app runs on this host", async () => {
    const said = "Kept for the person and delivered from Builder: desktop shown, "
      + "phone not alerted (no phone paired with this host gets messages).";
    const app = { port: 1, token: "t", capabilities: ["agent.notify_v1"] };
    // A server that never ran the app, and one whose app quit and left its descriptor behind.
    const quit = spawnSync(process.execPath, ["-e", ""]).pid;
    for (const descriptor of [null, { ...app, processId: quit }]) {
      expect(await notify(["Build is green"], descriptor)).toEqual({ code: 0, stdout: `${said} ${OTHER_PHONES}\nThis is message 9.\n` });
    }
    // The person's own computer: its app runs, or is one from before a descriptor named its process.
    for (const descriptor of [{ ...app, processId: process.pid }, app]) {
      expect(await notify(["Build is green"], descriptor)).toEqual({ code: 0, stdout: `${said}\nThis is message 9.\n` });
    }
  });

  it("leaves the codes of --json as they were", async () => {
    const { code, stdout } = await notify(["--json", "Build is green"], null);
    expect(code).toBe(0);
    expect(JSON.parse(stdout)).toEqual({ ok: true, ...receipt });
  });
});
