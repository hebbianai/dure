import { beforeEach, describe, expect, it, vi } from "vitest";
import { type AccountSheetActions, renderAccountSheet } from "./accountSwitchView";
import { t } from "./i18n";
import type { SessionAccountChoice } from "./sessionAccountWire";

const ACCOUNTS: SessionAccountChoice[] = [
  { current: false, pending: false },
  {
    account_id: "acct-work",
    label: "Work",
    current: true,
    pending: false,
    usage: { used_percent: 100, window: "five_hour", resets_in: "1h 20m" },
    agent_ran: true,
  },
  {
    account_id: "acct-spare",
    label: "Spare",
    current: false,
    pending: false,
    usage: { used_percent: 12, window: "weekly" },
    separate_limits: [
      { name: "Fable 5.1", used_percent: 100, window: "weekly", resets_in: "1d 2h" },
      { name: "Opus", used_percent: 30, window: "weekly" },
    ],
  },
];

function actions(overrides: Partial<AccountSheetActions> = {}): AccountSheetActions {
  return {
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
    ...overrides,
  };
}

beforeEach(() => {
  document.body.replaceChildren();
});

describe("renderAccountSheet", () => {
  it("names a login nothing names in the phone's own words, with its id, over the computer's label", () => {
    const host = renderAccountSheet(
      {
        session: "claude-2",
        computer: "Laptop",
        stage: {
          kind: "ready",
          accounts: [
            ...ACCOUNTS,
            {
              account_id: "acc-Hzk7OFil",
              label: "Unnamed login · acc-Hzk7OFil",
              unnamed: true,
              current: false,
              pending: false,
            },
            {
              account_id: "acc-a-very-long-registry-id",
              unnamed: true,
              current: false,
              pending: false,
            },
          ],
        },
      },
      actions(),
    );
    const name = (id: string) =>
      host.querySelector(`[data-account="${id}"] .account-sheet__name`)?.textContent;
    expect(name("acc-Hzk7OFil")).toBe(t("account.unnamed", { id: "acc-Hzk7OFil" }));
    expect(name("acc-a-very-long-registry-id")).toBe(
      t("account.unnamed", { id: "acc-a-very-…" }),
    );
    // A named login keeps the computer's label.
    expect(name("acct-work")).toBe("Work");
  });

  it("shows the current account with its usage, apart from the ones to switch to", () => {
    const host = renderAccountSheet(
      { session: "claude-2", computer: "Laptop", stage: { kind: "ready", accounts: ACCOUNTS } },
      actions(),
    );
    document.body.append(host);

    const headings = [...host.querySelectorAll(".account-sheet__heading")].map((node) => node.textContent);
    expect(headings).toEqual([t("account.current"), t("account.switchTo")]);
    const current = host.querySelector<HTMLElement>('[data-account="acct-work"]');
    expect(current?.tagName).toBe("DIV");
    const currentLine = current?.querySelector(".account-sheet__detail");
    expect(currentLine?.textContent).toBe("100% of the 5-hour limit used · resets in 1\u00a0hr\u00a020\u00a0min");
    expect(currentLine?.classList.contains("account-sheet__detail--limited")).toBe(true);
    expect(host.querySelector('[data-account="default"] .account-sheet__name')?.textContent).toBe(
      t("account.default"),
    );
    expect(host.querySelector('[data-account="default"] .account-sheet__detail')?.textContent).toBe(
      t("account.usage.unknown"),
    );
  });

  /** An account with room overall can still refuse one model: each separate
   * limit gets its own line, and only the full one reads as at its limit. */
  it("lists an account's separate limits under its general one", () => {
    const host = renderAccountSheet(
      { session: "claude-2", computer: "Laptop", stage: { kind: "ready", accounts: ACCOUNTS } },
      actions(),
    );
    document.body.append(host);

    const lines = [...host.querySelectorAll<HTMLElement>('[data-account="acct-spare"] .account-sheet__detail')];
    expect(lines.map((line) => line.textContent)).toEqual([
      "12% of the weekly limit used",
      "100% of the Fable 5.1 weekly limit used · resets in 1\u00a0day\u00a02\u00a0hr",
      "30% of the Opus weekly limit used",
    ]);
    expect(lines.map((line) => line.classList.contains("account-sheet__detail--limited"))).toEqual([
      false,
      true,
      false,
    ]);
  });

  /** An account with no limit over every model, such as an Antigravity one,
   * reads by the quotas its computer sends, under the phone's own words for it. */
  it("describes an account without a general limit by its separate limit alone", () => {
    const quota: SessionAccountChoice = {
      account_id: "acct-agy",
      label: "Agy",
      current: false,
      pending: false,
      separate_limits: [{ name: "Gemini Models", used_percent: 41, window: "weekly", resets_in: "3d 1h" }],
    };
    const host = renderAccountSheet(
      { session: "agy-2", computer: "Laptop", stage: { kind: "ready", accounts: [quota] } },
      actions(),
    );
    document.body.append(host);

    expect(
      [...host.querySelectorAll('[data-account="acct-agy"] .account-sheet__detail')].map((line) => line.textContent),
    ).toEqual(["41% of the Gemini Models weekly limit used · resets in 3\u00a0days\u00a01\u00a0hr"]);
  });

  it("shows blocked colour on a signed-out current account, disables signed-out switch targets, and keeps waiting switches visible", () => {
    const now = new Date();
    const at = (h: number, m: number) =>
      new Date(now.getFullYear(), now.getMonth(), now.getDate(), h, m, 0).getTime();
    const currentOut: SessionAccountChoice = {
      account_id: "acct-work",
      label: "Work",
      current: true,
      pending: false,
      signed_out: { since_ms: at(22, 41), last_seen: "login_refused" },
    };
    const spareOut: SessionAccountChoice = {
      account_id: "acct-spare",
      label: "Spare",
      current: false,
      pending: false,
      usage: { used_percent: 12, window: "five_hour", resets_in: "2h" },
      signed_out: { since_ms: at(9, 15), last_seen: "login_expired" },
    };
    const waitingOut: SessionAccountChoice = {
      account_id: "acct-waiting",
      label: "Waiting",
      current: false,
      pending: true,
      signed_out: { since_ms: at(10, 5), last_seen: "no_stored_login" },
    };
    const choose = vi.fn();
    const cancelSwitch = vi.fn();
    const host = renderAccountSheet(
      {
        session: "claude-2",
        computer: "Laptop",
        provider: "claude",
        stage: { kind: "ready", accounts: [currentOut, spareOut, waitingOut] },
      },
      actions({ choose, cancelSwitch }),
    );
    document.body.append(host);

    // Current signed-out account uses the blocked tone (not red).
    const workLines = [...host.querySelectorAll('[data-account="acct-work"] .account-sheet__detail')];
    expect(workLines.map((line) => line.textContent)).toEqual([
      "Signed out since 10:41 PM. Claude Code refused the sign-in.",
    ]);
    expect(workLines[0]?.classList.contains("account-sheet__detail--blocked")).toBe(true);
    expect(workLines[0]?.classList.contains("account-sheet__detail--limited")).toBe(false);

    // Spare signed-out account under Switch to is a dimmed non-button with quiet text + computer sign-in hint.
    const spareRow = host.querySelector<HTMLElement>('[data-account="acct-spare"]');
    expect(spareRow?.tagName).toBe("DIV");
    expect(spareRow?.classList.contains("account-sheet__row--disabled")).toBe(true);
    const spareLines = [...(spareRow?.querySelectorAll(".account-sheet__detail") ?? [])];
    expect(spareLines.map((line) => line.textContent)).toEqual([
      "Signed out since 9:15 AM. The sign-in expired. Sign in on the computer.",
    ]);
    expect(spareLines[0]?.classList.contains("account-sheet__detail--limited")).toBe(false);
    expect(spareLines[0]?.classList.contains("account-sheet__detail--blocked")).toBe(false);
    spareRow?.click();
    expect(choose).not.toHaveBeenCalled();

    // Waiting switch on a signed-out account keeps its waiting line, signed-out line, and Cancel switch button.
    const waitingRow = host.querySelector<HTMLButtonElement>('[data-account="acct-waiting"]');
    expect(waitingRow?.tagName).toBe("BUTTON");
    expect(waitingRow?.classList.contains("account-sheet__row--disabled")).toBe(false);
    const waitingLines = [...(waitingRow?.querySelectorAll(".account-sheet__detail") ?? [])];
    expect(waitingLines.map((line) => line.textContent)).toEqual([
      t("account.pendingWhenIdle"),
      "Signed out since 10:05 AM. No sign-in is stored for it. Sign in on the computer.",
    ]);
    expect(waitingRow?.querySelector(".account-sheet__cancel")?.textContent).toBe(
      t("account.cancelSwitch"),
    );
    waitingRow?.click();
    expect(cancelSwitch).toHaveBeenCalledOnce();
    expect(cancelSwitch).toHaveBeenCalledWith(waitingOut);
  });

  it("shows when a sign-in ends within a week on working accounts, keeping switch targets clickable", () => {
    const inOneDay = Date.now() + 24 * 60 * 60 * 1000;
    const inThreeDays = Date.now() + 3 * 24 * 60 * 60 * 1000;
    const inTenDays = Date.now() + 10 * 24 * 60 * 60 * 1000;
    const expectedDate = new Intl.DateTimeFormat("en", { month: "long", day: "numeric" }).format(
      new Date(inThreeDays),
    );
    const expectedTomorrow = t("agents.status.signInEndsTomorrow");
    const expectedLine = `Sign-in ends ${expectedDate}`;
    const currentExpiring: SessionAccountChoice = {
      account_id: "acct-work",
      label: "Work",
      current: true,
      pending: false,
      usage: { used_percent: 40, window: "weekly", resets_in: "2d 4h" },
      login_expires_at_ms: inOneDay,
    };
    const spareExpiring: SessionAccountChoice = {
      account_id: "acct-spare",
      label: "Spare",
      current: false,
      pending: false,
      usage: { used_percent: 12, window: "five_hour", resets_in: "2h" },
      login_expires_at_ms: inThreeDays,
    };
    const farAway: SessionAccountChoice = {
      account_id: "acct-fresh",
      label: "Fresh",
      current: false,
      pending: false,
      usage: { used_percent: 5, window: "weekly" },
      login_expires_at_ms: inTenDays,
    };
    const choose = vi.fn();
    const host = renderAccountSheet(
      {
        session: "claude-2",
        computer: "Laptop",
        provider: "claude",
        stage: { kind: "ready", accounts: [currentExpiring, spareExpiring, farAway] },
      },
      actions({ choose }),
    );
    document.body.append(host);

    const workLines = [...host.querySelectorAll('[data-account="acct-work"] .account-sheet__detail')];
    expect(workLines.map((line) => line.textContent)).toContain(expectedTomorrow);
    expect(
      workLines.find((line) => line.textContent === expectedTomorrow)?.classList.contains("account-sheet__detail--blocked"),
    ).toBe(true);

    const spareRow = host.querySelector<HTMLButtonElement>('[data-account="acct-spare"]');
    expect(spareRow?.tagName).toBe("BUTTON");
    const spareLines = [...(spareRow?.querySelectorAll(".account-sheet__detail") ?? [])];
    expect(spareLines.map((line) => line.textContent)).toContain(expectedLine);
    expect(
      spareLines.find((line) => line.textContent === expectedLine)?.classList.contains("account-sheet__detail--blocked"),
    ).toBe(false);
    spareRow?.click();
    expect(choose).toHaveBeenCalledWith(spareExpiring);

    const freshLines = [...host.querySelectorAll('[data-account="acct-fresh"] .account-sheet__detail')].map(
      (line) => line.textContent,
    );
    expect(freshLines.some((line) => line?.startsWith("Sign-in ends"))).toBe(false);
  });

  /** A new session on an account no agent has run on may open on the
   * provider's one-time notice, which waits for a person. Only the
   * computer's "no" draws the line: an answer that does not say (an older
   * computer, the default account) is not one. */
  it("says which account no agent has run on, only when the computer says so", () => {
    const fresh: SessionAccountChoice = {
      account_id: "acct-new",
      label: "New",
      current: false,
      pending: false,
      agent_ran: false,
    };
    const host = renderAccountSheet(
      { session: "claude-2", computer: "Laptop", stage: { kind: "ready", accounts: [...ACCOUNTS, fresh] } },
      actions(),
    );
    document.body.append(host);

    const lines = (account: string) =>
      [...host.querySelectorAll(`[data-account="${account}"] .account-sheet__detail`)].map(
        (line) => line.textContent,
      );
    expect(lines("acct-new")).toEqual([t("account.usage.unknown"), t("account.noAgentRanYet")]);
    for (const account of ["default", "acct-work", "acct-spare"]) {
      expect(lines(account)).not.toContain(t("account.noAgentRanYet"));
    }
  });

  it("chooses another account, never the current one", () => {
    const choose = vi.fn();
    const host = renderAccountSheet(
      { session: "claude-2", computer: "Laptop", stage: { kind: "ready", accounts: ACCOUNTS } },
      actions({ choose }),
    );
    document.body.append(host);

    host.querySelector<HTMLButtonElement>('[data-account="acct-spare"]')?.click();
    host.querySelector<HTMLElement>('[data-account="acct-work"]')?.click();
    expect(choose).toHaveBeenCalledOnce();
    expect(choose).toHaveBeenCalledWith(ACCOUNTS[2]);
  });

  /** A switch restarts the session; the sheet asks before anything is sent. */
  it("asks for the restart before confirming", () => {
    const confirm = vi.fn();
    const cancelConfirm = vi.fn();
    const host = renderAccountSheet(
      {
        session: "claude-2",
        computer: "Laptop",
        stage: { kind: "ready", accounts: ACCOUNTS, confirm: ACCOUNTS[2] },
      },
      actions({ confirm, cancelConfirm }),
    );
    document.body.append(host);

    const dialog = host.querySelector(".confirm-dialog");
    expect(dialog?.querySelector(".confirm-dialog__title")?.textContent).toBe(
      t("account.confirm.title", { account: "Spare" }),
    );
    const [cancel, restart] = [...(dialog?.querySelectorAll<HTMLButtonElement>("button") ?? [])];
    expect(restart?.textContent).toBe(t("account.confirm.action"));
    restart?.click();
    cancel?.click();
    expect(confirm).toHaveBeenCalledOnce();
    expect(cancelConfirm).toHaveBeenCalledOnce();
  });

  /** The account a switch waits for is pressed to change one's mind (#3902):
   * its row says so, and one press takes the switch back with no question. */
  it("says Cancel switch on the account a switch waits for, and takes the switch back with one press", () => {
    const waiting: SessionAccountChoice[] = [ACCOUNTS[0], ACCOUNTS[1], { ...ACCOUNTS[2], pending: true }];
    const choose = vi.fn();
    const cancelSwitch = vi.fn();
    const host = renderAccountSheet(
      { session: "claude-2", computer: "Laptop", stage: { kind: "ready", accounts: waiting } },
      actions({ choose, cancelSwitch }),
    );
    document.body.append(host);

    const row = host.querySelector<HTMLButtonElement>('[data-account="acct-spare"]');
    // It names its act: a bare Cancel in a sheet reads as closing the sheet.
    expect(row?.querySelector(".account-sheet__cancel")?.textContent).toBe(t("account.cancelSwitch"));
    expect(host.querySelectorAll(".account-sheet__cancel")).toHaveLength(1);
    row?.click();
    expect(cancelSwitch).toHaveBeenCalledWith(waiting[2]);
    expect(choose).not.toHaveBeenCalled();

    const going = renderAccountSheet(
      { session: "claude-2", computer: "Laptop", stage: { kind: "ready", accounts: waiting, switching: waiting[2] } },
      actions(),
    );
    expect(going.querySelector(".account-sheet__waiting")?.textContent).toBe(t("account.cancelling", { account: "Spare" }));
  });

  /** With no account in use listed there is nothing to stay on: the press is
   * the switch it always was, and the row keeps its mark. */
  it("keeps the waiting account an ordinary choice when no account in use is listed", () => {
    const waiting: SessionAccountChoice[] = [ACCOUNTS[0], { ...ACCOUNTS[2], pending: true }];
    const choose = vi.fn();
    const cancelSwitch = vi.fn();
    const host = renderAccountSheet(
      { session: "claude-2", computer: "Laptop", stage: { kind: "ready", accounts: waiting } },
      actions({ choose, cancelSwitch }),
    );
    document.body.append(host);

    const row = host.querySelector<HTMLButtonElement>('[data-account="acct-spare"]');
    expect(row?.querySelector(".account-sheet__cancel")).toBeNull();
    expect(row?.querySelector(".account-sheet__mark--pending")).not.toBeNull();
    row?.click();
    expect(choose).toHaveBeenCalledWith(waiting[1]);
    expect(cancelSwitch).not.toHaveBeenCalled();
  });

  it("locks the list while a switch is on its way and says where it is going", () => {
    const host = renderAccountSheet(
      {
        session: "claude-2",
        computer: "Laptop",
        stage: { kind: "ready", accounts: ACCOUNTS, switching: ACCOUNTS[2] },
      },
      actions(),
    );
    document.body.append(host);

    expect(host.querySelector(".account-sheet__waiting")?.textContent).toBe(
      t("account.switching", { account: "Spare" }),
    );
    const buttons = [...host.querySelectorAll<HTMLButtonElement>("button.account-sheet__row")];
    expect(buttons.every((button) => button.disabled)).toBe(true);
  });

  it("says a refusal as an alert and offers to ask again after a failed read", () => {
    const reload = vi.fn();
    const refused = renderAccountSheet(
      {
        session: "claude-2",
        computer: "Laptop",
        stage: { kind: "ready", accounts: ACCOUNTS, notice: { tone: "error", text: "busy" } },
      },
      actions(),
    );
    expect(refused.querySelector(".account-sheet__notice--error")?.getAttribute("role")).toBe("alert");

    const failed = renderAccountSheet(
      { session: "claude-2", computer: "Laptop", stage: { kind: "failed", message: "offline" } },
      actions({ reload }),
    );
    document.body.append(failed);
    [...failed.querySelectorAll<HTMLButtonElement>("button")]
      .find((button) => button.textContent === t("account.reload"))
      ?.click();
    expect(reload).toHaveBeenCalledOnce();
  });

  it("lists outside-project choices last, dimmed and unpressable, with one line (#4643)", () => {
    const choose = vi.fn();
    const accounts: SessionAccountChoice[] = [
      { account_id: "acct-work", label: "Work", current: true, pending: false, usage: { used_percent: 20, window: "five_hour" } },
      { account_id: "acct-personal", label: "Personal", current: false, pending: false, outside_project: "Enterprise Billing Platform", usage: { used_percent: 10, window: "five_hour" }, agent_ran: false },
      { account_id: "acct-backup", label: "Backup", current: false, pending: false, usage: { used_percent: 45, window: "five_hour" } },
    ];
    const host = renderAccountSheet(
      { session: "claude-2", computer: "Mac Studio", stage: { kind: "ready", accounts } },
      actions({ choose }),
    );
    document.body.append(host);

    const rows = [...host.querySelectorAll<HTMLElement>(".account-sheet__row")];
    // Current first, then allowed Backup, then outside-project Personal last.
    expect(rows.map((r) => r.dataset.account)).toEqual(["acct-work", "acct-backup", "acct-personal"]);
    const personal = rows[2]!;
    expect(personal.tagName).toBe("DIV");
    expect(personal.classList.contains("account-sheet__row--disabled")).toBe(true);
    const details = [...personal.querySelectorAll(".account-sheet__detail")].map((el) => el.textContent);
    expect(details).toEqual([
      "Not one of Enterprise Billing Platform's accounts. Switch in Dure on Mac Studio.",
    ]);
    personal.click();
    expect(choose).not.toHaveBeenCalled();

    // Allowed Backup stays pressable.
    expect(rows[1]!.tagName).toBe("BUTTON");
    rows[1]!.click();
    expect(choose).toHaveBeenCalledWith(accounts[2]);
  });

  it("ignores absent or unknown outside_project values from older or newer computers (#4643)", () => {
    const choose = vi.fn();
    const accounts: SessionAccountChoice[] = [
      { account_id: "acct-work", label: "Work", current: true, pending: false },
      { account_id: "acct-older", label: "Older", current: false, pending: false },
      { account_id: "acct-weird", label: "Weird", current: false, pending: false, outside_project: { unknown: true } as unknown as string },
    ];
    const host = renderAccountSheet(
      { session: "claude-2", computer: "Mac Studio", stage: { kind: "ready", accounts } },
      actions({ choose }),
    );
    document.body.append(host);

    const buttons = [...host.querySelectorAll<HTMLButtonElement>("button.account-sheet__row")];
    expect(buttons.map((b) => b.dataset.account)).toEqual(["acct-older", "acct-weird"]);
    buttons[1]!.click();
    expect(choose).toHaveBeenCalledWith(accounts[2]);
  });

  it("keeps a waiting switch in place with its waiting line and Cancel switch even when outside the project's set (#4643)", () => {
    const cancelSwitch = vi.fn();
    const accounts: SessionAccountChoice[] = [
      { account_id: "acct-work", label: "Work", current: true, pending: false, usage: { used_percent: 30, window: "five_hour" } },
      { account_id: "acct-waiting", label: "Waiting Outside", current: false, pending: true, outside_project: "Enterprise Portal", usage: { used_percent: 15, window: "five_hour" } },
      { account_id: "acct-backup", label: "Backup", current: false, pending: false, usage: { used_percent: 40, window: "five_hour" } },
      { account_id: "acct-personal", label: "Personal", current: false, pending: false, outside_project: "Enterprise Portal", usage: { used_percent: 5, window: "five_hour" } },
    ];
    const host = renderAccountSheet(
      { session: "claude-2", computer: "Mac Studio", stage: { kind: "ready", accounts } },
      actions({ cancelSwitch }),
    );
    document.body.append(host);

    const rows = [...host.querySelectorAll<HTMLElement>(".account-sheet__row")];
    // Waiting switch stays in its place ahead of Personal; only non-waiting Personal moves last.
    expect(rows.map((r) => r.dataset.account)).toEqual(["acct-work", "acct-waiting", "acct-backup", "acct-personal"]);
    const waitingRow = rows[1]!;
    expect(waitingRow.tagName).toBe("BUTTON");
    expect(waitingRow.classList.contains("account-sheet__row--disabled")).toBe(false);
    expect(waitingRow.querySelector(".account-sheet__cancel")?.textContent).toBe(t("account.cancelSwitch"));
    expect(waitingRow.textContent).not.toContain("Not one of");
    expect(waitingRow.textContent).toContain("Switches when idle");
    waitingRow.click();
    expect(cancelSwitch).toHaveBeenCalledWith(accounts[1]);
  });

  it("Step B: makes confirmable outside-project rows pressable with the sentence plus usage/limit/first-run facts and opens a two-paragraph confirmation dialog (#4643)", () => {
    const choose = vi.fn();
    const confirmChoice: SessionAccountChoice = {
      account_id: "acct-personal",
      label: "Personal",
      current: false,
      pending: false,
      outside_project: "enterprise-billing-and-customer-portal-v2",
      outside_project_confirm: {
        agent_id: "agent-1",
        project_id: "project-1",
        project_name: "enterprise-billing-and-customer-portal-v2",
        set_tag: "v1:abc",
      },
      usage: { used_percent: 100, window: "five_hour", resets_in: "2h 10m" },
      separate_limits: [{ name: "Opus", used_percent: 100, window: "weekly", resets_in: "3d 1h" }],
      agent_ran: false,
    };
    const accounts: SessionAccountChoice[] = [
      { account_id: "acct-work", label: "Work", current: true, pending: false },
      confirmChoice,
      { account_id: "acct-backup", label: "Backup", current: false, pending: false },
    ];
    const host = renderAccountSheet(
      { session: "claude-review", computer: "Mac Studio", stage: { kind: "ready", accounts } },
      actions({ choose }),
    );
    document.body.append(host);

    const rows = [...host.querySelectorAll<HTMLElement>(".account-sheet__row")];
    expect(rows.map((r) => r.dataset.account)).toEqual(["acct-work", "acct-backup", "acct-personal"]);
    const personal = rows[2]!;
    expect(personal.tagName).toBe("BUTTON");
    expect(personal.classList.contains("account-sheet__row--disabled")).toBe(false);
    const details = [...personal.querySelectorAll(".account-sheet__detail")];
    expect(details.map((el) => el.textContent)).toEqual([
      "Not one of enterprise-billing-and-customer-portal-v2's accounts.",
      "100% of the 5-hour limit used · resets in 2\u00a0hr\u00a010\u00a0min",
      "100% of the Opus weekly limit used · resets in 3\u00a0days\u00a01\u00a0hr",
      t("account.noAgentRanYet"),
    ]);
    expect(details[0]!.classList.contains("account-sheet__detail--limited")).toBe(false);
    expect(details[1]!.classList.contains("account-sheet__detail--limited")).toBe(true);
    expect(details[2]!.classList.contains("account-sheet__detail--limited")).toBe(true);
    personal.click();
    expect(choose).toHaveBeenCalledWith(confirmChoice);

    const confirming = renderAccountSheet(
      {
        session: "claude-review",
        computer: "Mac Studio",
        stage: { kind: "ready", accounts, confirm: confirmChoice },
      },
      actions(),
    );
    const dialog = confirming.querySelector(".confirm-dialog");
    expect(dialog?.getAttribute("aria-describedby")).toBe(
      "confirm-dialog-lead confirm-dialog-description",
    );
    expect(confirming.querySelector(".confirm-dialog__lead")?.textContent).toBe(
      "Personal isn't one of enterprise-billing-and-customer-portal-v2's accounts. claude-review stays on it until you move it.",
    );
    expect(confirming.querySelector(".confirm-dialog__description")?.textContent).toBe(
      "The session restarts on Personal and continues the same conversation.",
    );
    expect(confirming.querySelector(".confirm-dialog__button--confirm")?.textContent).toBe(
      t("account.confirm.action"),
    );

    // An ordinary in-set confirmation keeps the single grey paragraph including
    // the idle-wait sentence.
    const ordinaryConfirm = renderAccountSheet(
      {
        session: "claude-review",
        computer: "Mac Studio",
        stage: { kind: "ready", accounts, confirm: accounts[2] },
      },
      actions(),
    );
    expect(ordinaryConfirm.querySelector(".confirm-dialog__lead")).toBeNull();
    expect(ordinaryConfirm.querySelector(".confirm-dialog")?.getAttribute("aria-describedby")).toBe(
      "confirm-dialog-description",
    );
    expect(ordinaryConfirm.querySelector(".confirm-dialog__description")?.textContent).toBe(
      "The session restarts on Backup and continues the same conversation. If it is working, the switch waits until it is idle.",
    );
  });
});
