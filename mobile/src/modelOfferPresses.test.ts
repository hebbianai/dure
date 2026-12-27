import { expect, it, vi } from "vitest";
import type { HubAgentSettingRefusal, HubModelOffer } from "@/lib/hub/agentSettingWire";
import type { HubSessions } from "./allSessions";
import type { NeedsYouCard } from "./homeProjection";
import { t } from "./i18n";
import { createModelOfferPresses } from "./modelOfferPresses";

const OFFER: HubModelOffer = { group: "Claude and GPT models", stop: "turn-4", model: "gemini-4-neon", name: "Gemini 4 Neon" };

function setUp(answer: () => Promise<{ applied: boolean; code: HubAgentSettingRefusal | null }>) {
  let row: HubModelOffer | undefined = OFFER;
  let reachable = true;
  const hub = (hubId: string, offer: HubModelOffer | undefined, answers = true) =>
    ({ hubId, reachable: answers, sessions: [{ presentation: { agentId: "agent-1", ...(offer && { goOnWithModel: offer }) } }] }) as unknown as HubSessions;
  const apply = vi.fn((..._: unknown[]) => answer());
  const changed = vi.fn();
  const refresh = vi.fn(async () => {});
  const presses = createModelOfferPresses({
    apply, changed, refresh,
    hubs: () => [hub("away", OFFER, false), hub("older", undefined), hub("mac", row, reachable)],
  });
  const press = () => presses({ view: { agentId: "agent-1", goOnWithModel: row } } as unknown as NeedsYouCard);
  return { apply, changed, refresh, press, says: (next: HubModelOffer | undefined) => { row = next; }, leaves: () => { reachable = false; } };
}

it("sends the offer back to the computer that made it, once while it is on its way", async () => {
  let done = (_: { applied: boolean; code: null }) => {};
  const phone = setUp(() => new Promise((resolve) => { done = resolve; }));
  phone.refresh.mockImplementation(async () => phone.says({ ...OFFER, moving: true }));
  phone.press()?.run();
  expect(phone.press()?.moving).toBe(true);
  phone.press()?.run();
  expect(phone.apply.mock.calls).toEqual([["mac", "agent-1", { kind: "go_on_with_model", stop: "turn-4", model: "gemini-4-neon" }]]);
  done({ applied: true, code: null });
  await vi.waitFor(() => expect(phone.changed).toHaveBeenCalledTimes(2));
  // The row says the rest.
  expect(phone.refresh).toHaveBeenCalledOnce();
  expect(phone.press()?.moving).toBe(true);
  phone.says({ ...OFFER, failed: "unchanged" });
  expect(phone.press()).toMatchObject({ moving: false, problem: t("agents.chat.recovery.goOnWithModelFailed") });
});

it.each([
  ["screen_unreachable", "hub.refused.screenUnreachable"],
  ["apply_failed", "agents.chat.recovery.goOnWithModelFailed"],
  ["screen_silent", "agents.chat.recovery.goOnWithModelUnconfirmed"],
  [null, "agents.chat.recovery.goOnWithModelUnconfirmed"],
] as const)("says why the computer didn't take the press (%s), until another stop", async (code, key) => {
  const phone = setUp(async () => ({ applied: false, code }));
  phone.press()?.run();
  await vi.waitFor(() => expect(phone.press()).toMatchObject({ moving: false, problem: t(key) }));
  phone.says({ ...OFFER, stop: "turn-9" });
  expect(phone.press()?.problem).toBeUndefined();
});

it("doesn't say that the model stayed when the answer was lost", async () => {
  const phone = setUp(() => Promise.reject(new Error("connection reset")));
  phone.press()?.run();
  await vi.waitFor(() => expect(phone.press()).toMatchObject({ moving: false, problem: t("agents.chat.recovery.goOnWithModelUnconfirmed") }));
});

it("lets the computer say what came of a press whose answer was lost", async () => {
  const phone = setUp(() => Promise.reject(new Error("connection reset")));
  phone.press()?.run();
  await vi.waitFor(() => expect(phone.press()?.problem).toBe(t("agents.chat.recovery.goOnWithModelUnconfirmed")));
  phone.says({ ...OFFER, failed: "untold" });
  expect(phone.press()?.problem).toContain(t("agents.chat.recovery.goOnWithModelUntold", { model: "Gemini 4 Neon" }));
});

it("says what the computer's own press came to, and reads a word it doesn't know as unconfirmed", () => {
  const phone = setUp(async () => ({ applied: true, code: null }));
  phone.says({ ...OFFER, failed: "untold" });
  expect(phone.press()?.problem).toBe(
    `${t("agents.chat.recovery.goOnWithModelUntold", { model: "Gemini 4 Neon" })} ${t("agents.chat.recovery.goOnAgain")}`,
  );
  phone.says({ ...OFFER, failed: "a_later_word" as never });
  expect(phone.press()?.problem).toBe(t("agents.chat.recovery.goOnWithModelUnconfirmed"));
});

it("offers nothing without an offer, or while no computer that made it answers", () => {
  const phone = setUp(async () => ({ applied: true, code: null }));
  phone.leaves();
  expect(phone.press()).toBeUndefined();
  phone.says(undefined);
  expect(phone.press()).toBeUndefined();
});
