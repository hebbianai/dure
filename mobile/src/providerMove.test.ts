import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { type AccountSheetActions, type AccountSheetModel, renderAccountSheet } from "./accountSwitchView";
import { t } from "./i18n";
import { moveConfirmCopy, moveNotice, moveRetryKeepsPress, moveSectionAfter, type ProviderMoveSection, providerMoveSection, SECOND_LIST_WAIT_MS } from "./providerMove";
import type { ProviderMoveAnswer, ProviderMoveOffer } from "./providerMoveWire";

const provider = "Codex";
const computer = "Laptop";

const offer = (overrides: Partial<ProviderMoveOffer> = {}): ProviderMoveOffer => ({
  agent_id: "agent-1",
  from_provider: "claude",
  to_provider: "codex",
  after: "goes_on",
  logins: [
    { selectable: false, reason: "signed_out", signed_out: { last_seen: "not_signed_in" } },
    { account_id: "codex-work", label: "Work", selectable: true, usage: { used_percent: 12, window: "weekly" } },
  ],
  ...overrides,
});

function sheet(move: ProviderMoveSection | undefined, stage: Partial<Extract<AccountSheetModel["stage"], { kind: "ready" }>> = {}) {
  const actions: AccountSheetActions = {
    dismiss: vi.fn(),
    reload: vi.fn(),
    choose: vi.fn(),
    cancelSwitch: vi.fn(),
    confirm: vi.fn(),
    cancelConfirm: vi.fn(),
    chooseMove: vi.fn(),
    confirmMove: vi.fn(),
    cancelMove: vi.fn(),
    reloadMove: vi.fn(),
  };
  const host = renderAccountSheet(
    {
      session: "cedar",
      computer,
      provider: "claude",
      stage: {
        kind: "ready",
        accounts: [
          { account_id: "claude-work", label: "Work", current: true, pending: false },
          { account_id: "claude-spare", label: "Spare", current: false, pending: false },
        ],
        ...(move && { move }),
        ...stage,
      },
    },
    actions,
  );
  document.body.replaceChildren(host);
  const login = (id: string) => host.querySelector<HTMLElement>(`[data-move-account="${id}"]`);
  return { host, actions, login, account: () => host.querySelector<HTMLButtonElement>('[data-account="claude-spare"]') };
}
const offered = (overrides?: Partial<ProviderMoveOffer>): ProviderMoveSection => ({ kind: "offer", offer: offer(overrides) });

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

describe("the other provider's section", () => {
  it("is not there where the computer offers none", () => {
    expect(sheet(undefined).host.querySelector(".account-sheet__move")).toBeNull();
  });

  it("offers a login only on a plain yes, and says why the others can't be chosen", () => {
    const { login, actions, host } = sheet(
      offered({
        logins: [
          { account_id: "newer", label: "Newer", selectable: false, reason: "a_reason_from_a_newer_computer" },
          { account_id: "silent", label: "Silent" },
          { account_id: "outside", label: "Outside", selectable: false, reason: "outside_project", outside_project: "cedar" },
          { account_id: "full", label: "Full", selectable: false, reason: "at_limit", usage: { used_percent: 100, window: "weekly" } },
          { account_id: "codex-work", label: "Work", selectable: true },
        ],
      }),
    );
    expect(host.textContent).toContain(t("move.heading", { provider }));
    login("codex-work")?.click();
    expect(actions.chooseMove).toHaveBeenCalledOnce();
    for (const id of ["newer", "silent", "outside", "full"]) expect(login(id)).not.toBeInstanceOf(HTMLButtonElement);
    const onComputer = t("move.onComputer", { computer });
    expect(login("newer")?.textContent).toContain(onComputer);
    expect(login("silent")?.textContent).toContain(onComputer);
    expect(login("outside")?.textContent).toContain(t("account.outsideProject", { project: "cedar", computer }));
    expect(login("full")?.textContent).not.toContain(onComputer);
    expect(login("full")?.querySelector(".account-sheet__detail--limited")).not.toBeNull();
  });

  it("puts what keeps the agent from moving in place of the logins", () => {
    const plan = sheet(offered({ held: "plan" }));
    expect(plan.host.querySelector(".account-sheet__held")?.textContent).toBe(t("move.held.plan", { provider, computer }));
    expect(plan.login("codex-work")).toBeNull();
    const other = sheet(offered({ held: "a_newer_word" }));
    expect(other.host.querySelector(".account-sheet__held")?.textContent).toBe(t("move.held.otherChange", { provider }));
  });

  it("shows a waiting move alone with its Cancel, and locks the accounts above", () => {
    const { host, actions, login, account } = sheet(offered({ waiting: { change_id: "change-1", account_id: "codex-work" } }));
    expect(account()?.disabled).toBe(true);
    expect(login("default")).toBeNull();
    const row = host.querySelector<HTMLButtonElement>(".account-sheet__move button");
    expect(row?.textContent).toBe(`Work${t("move.waits", { provider })}${t("move.cancel")}`);
    row?.click();
    expect(actions.cancelMove).toHaveBeenCalledOnce();
  });

  it("says why the last move wasn't made, with the logins below", () => {
    const { host, login } = sheet(offered({ ended: "Codex is at its limit." }));
    expect(host.querySelector(".account-sheet__ended")?.textContent).toBe(t("move.ended", { provider, reason: "Codex is at its limit." }));
    expect(login("codex-work")).toBeInstanceOf(HTMLButtonElement);
    // A reason it has a word for is this phone's to say.
    const known = sheet(offered({ ended: "In the computer's language.", ended_code: "still_working" }));
    expect(known.host.querySelector(".account-sheet__ended")?.textContent).toBe(t("move.ended", { provider, reason: t("move.reason.stillWorking") }));
    const unknown = sheet(offered({ ended: "In the computer's language.", ended_code: "a_newer_word" }));
    expect(unknown.host.querySelector(".account-sheet__ended")?.textContent).toBe(t("move.ended", { provider, reason: "In the computer's language." }));
  });

  it("locks every row while a move is on its way", () => {
    const { host, login, account } = sheet(offered(), { moving: "move" });
    expect(host.textContent).toContain(t("move.moving", { provider }));
    expect((login("codex-work") as HTMLButtonElement).disabled).toBe(true);
    expect(account()?.disabled).toBe(true);
  });

  it("asks before the move, without the colour of a danger", () => {
    const { host, actions } = sheet(offered(), { moveConfirm: offer().logins[1] });
    const buttons = [...host.querySelectorAll<HTMLButtonElement>(".confirm-dialog button")];
    expect(host.querySelector(".confirm-dialog__button--confirm")).toBeNull();
    buttons.find((button) => button.textContent === t("move.confirm.action"))?.click();
    expect(actions.confirmMove).toHaveBeenCalledOnce();
  });
});

describe("the question", () => {
  it("names the account, or the default one, and what the agent does next", () => {
    const [byDefault, work] = offer().logins;
    expect(moveConfirmCopy(offer(), work)).toEqual({
      title: t("move.confirm.title", { provider, account: "Work" }),
      description: t("move.confirm.goesOn", { provider }),
    });
    expect(moveConfirmCopy(offer({ after: "waits_for_message" }), byDefault)).toEqual({
      title: t("move.confirm.titleDefault", { provider }),
      description: t("move.confirm.waitsForMessage", { provider }),
    });
    expect(moveConfirmCopy(offer({ after: "when_turn_ends" }), work).description).toBe(t("move.confirm.whenTurnEnds", { provider }));
  });
});

describe("the two lists are drawn once", () => {
  it("draws Try again for a second list that is late, and never the late one", async () => {
    let arrive!: (answer: ProviderMoveAnswer) => void;
    const asked = new Promise<ProviderMoveAnswer>((resolve) => {
      arrive = resolve;
    });
    const section = providerMoveSection(asked, SECOND_LIST_WAIT_MS);
    await vi.advanceTimersByTimeAsync(SECOND_LIST_WAIT_MS);
    arrive({ outcome: "listed", offer: offer() });
    expect(await section).toEqual({ kind: "failed" });

    const { host, actions } = sheet({ kind: "failed" });
    const again = host.querySelector<HTMLButtonElement>(".account-sheet__move button");
    expect(again?.textContent).toBe(t("move.tryAgain"));
    again?.click();
    expect(actions.reloadMove).toHaveBeenCalledOnce();
  });

  it("draws Try again after a failure, and nothing once the agent can't move", async () => {
    expect(await providerMoveSection(Promise.reject(new Error("offline")))).toEqual({ kind: "failed" });
    expect(await providerMoveSection(Promise.resolve({ outcome: "refused", code: "unsupported" }))).toBeUndefined();
  });
});

describe("what the sheet says of an answer", () => {
  const move = { kind: "move", login: offer().logins[1] } as const;
  const say = (answer: ProviderMoveAnswer, wish: Parameters<typeof moveNotice>[1] = move) => moveNotice(offer(), wish, answer, "cedar", computer);

  it("says a move was made only when the computer says so", () => {
    expect(say({ outcome: "moved" })).toEqual({ tone: "done", text: t("move.moved", { provider }) });
    expect(say({ outcome: "an_outcome_from_a_newer_computer" })?.tone).toBe("error");
    expect(say({ outcome: "in_progress" })).toEqual({ tone: "waiting", text: t("move.stillMoving", { provider }) });
  });

  it("says where an agent is that moved meanwhile", () => {
    expect(say({ outcome: "already_elsewhere", provider: "codex" })).toEqual({ tone: "done", text: t("move.alreadyThere", { provider }) });
    expect(say({ outcome: "already_elsewhere", provider: "newer" })?.text).toBe(t("move.elsewhere", { provider: "newer" }));
  });

  it("gives the computer's reason, and the account it stays on after a Cancel", () => {
    expect(say({ outcome: "refused", code: "failed", detail: "Unsent text." })?.text).toBe(t("move.failed", { provider, reason: "Unsent text." }));
    const detail = "In the computer's language.";
    expect(say({ outcome: "refused", code: "at_limit", detail })?.text).toBe(t("move.failed", { provider, reason: t("move.reason.atLimit", { provider }) }));
    expect(say({ outcome: "refused", code: "plan", detail })?.text).toBe(t("move.failed", { provider, reason: t("move.held.plan", { provider, computer }) }));
    expect(say({ outcome: "refused", code: "other_change", detail })?.text).toBe(t("move.failed", { provider, reason: t("move.held.otherChange", { provider }) }));
    expect(say({ outcome: "refused", code: "a_newer_word", detail })?.text).toBe(t("move.failed", { provider, reason: detail }));
    expect(say({ outcome: "cancelled" }, { kind: "cancel" })?.text).toBe(t("move.stays", { name: "cedar", provider: "Claude Code" }));
    expect(say({ outcome: "refused", code: "not_waiting", detail }, { kind: "cancel" })?.text).toBe(t("move.reason.notWaiting"));
  });

  it("leaves a move that waits to its own row, and says it here when that row is missing", () => {
    const waiting = offer({ waiting: { change_id: "change-1" } });
    expect(say({ outcome: "scheduled", offer: waiting })).toBeUndefined();
    expect(say({ outcome: "scheduled", offer: offer() })?.text).toBe(t("move.stays", { name: "cedar", provider: "Claude Code" }));
    // Made before the lost answer was read again: the offer leads back by now.
    expect(say({ outcome: "scheduled", provider: "codex", offer: { ...offer(), from_provider: "codex", to_provider: "claude" } })?.text).toBe(t("move.alreadyThere", { provider }));
    expect(say({ outcome: "scheduled" })?.text).toBe(t("move.waits", { provider }));
    expect(moveSectionAfter(offered(), { outcome: "scheduled" })).toEqual({ kind: "failed" });
    expect(moveSectionAfter(offered(), { outcome: "in_progress" })).toEqual(offered());
  });

  it("names a press again only while its outcome is unknown", () => {
    expect(moveRetryKeepsPress({ outcome: "in_progress" })).toBe(true);
    expect(moveRetryKeepsPress({ outcome: "refused", code: "failed" })).toBe(false);
    expect(moveRetryKeepsPress({ outcome: "moved" })).toBe(false);
  });
});
