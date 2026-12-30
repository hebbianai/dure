import { beforeEach, describe, expect, it } from "vitest";
import {
  accountConfirmCopy,
  accountHub,
  accountName,
  accountPress,
  accountSummaryText,
  canConfirmOutsideProject,
  choiceId,
  durationText,
  limitReached,
  outcomeNotice,
  outsideProjectConfirm,
  outsideProjectName,
  refusalText,
  resolveAccountSwitchAnswer,
  retryKeepsPress,
  separateLimitText,
  stayedAccount,
  usageText,
} from "./accountSwitch";
import { type HubSessions, routesForRow } from "./allSessions";
import { t } from "./i18n";
import type { HubProbeSession } from "./ipc";
import type { SessionAccountChoice, SessionAccountOutcome } from "./sessionAccountWire";
import { DEFAULT_SETTINGS_PREFERENCES, saveSettingsPreferences } from "./settingsPreferences";

function session(sessionId: string, overrides: Partial<HubProbeSession> = {}): HubProbeSession {
  return {
    session_id: sessionId,
    session_name: null,
    workspace_id: "workspace-1",
    session_class: "managed",
    lifecycle: "ready",
    provider_id: "claude-code",
    runner_principal: "local-user",
    runner_instance: "runner-1",
    channel_epoch: "1",
    host_instance_id: "host-1",
    terminal_epoch: "terminal-1",
    capabilities: [],
    ready: true,
    launch_program: null,
    box_id: "this-laptop",
    box_label: "Laptop",
    ...overrides,
  };
}

function hub(hubId: string, sessions: HubProbeSession[], reachable = true): HubSessions {
  return { hubId, hubLabel: hubId, reachable, sessions };
}

function answer(overrides: Partial<SessionAccountOutcome>): SessionAccountOutcome {
  return { outcome: "listed", accounts: [], detail: null, code: null, ...overrides };
}

beforeEach(() => {
  localStorage.clear();
  saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language: "en" });
});

describe("accountHub", () => {
  /** An older computer sends no account line, so it is never offered a switch. */
  it("offers a switch only where a reachable computer reported an account line", () => {
    const offered = (hubs: HubSessions[]) => accountHub(routesForRow({ census: [], hubs }, "s-1"));
    const withAccount = session("s-1", { presentation: { account: { label: "Work" } } });
    expect(offered([hub("old", [session("s-1")])])).toBeUndefined();
    expect(offered([hub("offline", [withAccount], false)])).toBeUndefined();
    expect(offered([hub("old", [session("s-1")]), hub("new", [withAccount])])?.hub.hubId).toBe("new");
  });
});

describe("account wording", () => {
  it("names the default account in the phone's own words", () => {
    expect(accountName({})).toBe(t("account.default"));
    expect(accountName({ label: "  " })).toBe(t("account.default"));
    expect(accountName({ label: "Work" })).toBe("Work");
    expect(choiceId({ current: false, pending: false })).toBeNull();
    expect(choiceId({ account_id: "acct-1", current: false, pending: false })).toBe("acct-1");
  });

  it("says a queued switch on the info line", () => {
    expect(accountSummaryText(session("s"))).toBeUndefined();
    expect(accountSummaryText(session("s", { presentation: { account: { label: "Work" } } }))).toBe("Work");
    expect(
      accountSummaryText(session("s", { presentation: { account: { label: "Work", pending: {} } } })),
    ).toBe("Work → Default account when idle");
  });

  it("puts the computer's compact duration into words, kept on one line, and keeps what it cannot read", () => {
    expect(durationText("3h 40m")).toBe("3\u00a0hr\u00a040\u00a0min");
    saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language: "ko" });
    expect(durationText("2d 4h")).toBe("2일\u00a04시간");
    expect(durationText("soon")).toBe("soon");
  });

  it("says which window the usage is for, and when it resets", () => {
    expect(usageText(undefined)).toBeUndefined();
    expect(usageText({ used_percent: 100, window: "five_hour", resets_in: "1h 20m" })).toBe(
      "100% of the 5-hour limit used · resets in 1\u00a0hr\u00a020\u00a0min",
    );
    expect(usageText({ used_percent: 40, window: "weekly" })).toBe("40% of the weekly limit used");
    expect(limitReached({ used_percent: 100, window: "weekly" })).toBe(true);
    expect(limitReached({ used_percent: 99, window: "weekly" })).toBe(false);
    expect(limitReached(null)).toBe(false);
  });

  /** A model's own limit reads under the provider's name for it; one it did
   * not name or give a period still says how much is used, never more. */
  it("says which model a separate limit is for, its window, and when it resets", () => {
    expect(
      separateLimitText({ name: "Fable 5.1", used_percent: 100, window: "weekly", resets_in: "1d 2h" }),
    ).toBe("100% of the Fable 5.1 weekly limit used · resets in 1\u00a0day\u00a02\u00a0hr");
    expect(separateLimitText({ name: "Spark", used_percent: 30, window: "five_hour" })).toBe(
      "30% of the Spark 5-hour limit used",
    );
    expect(separateLimitText({ name: " ", used_percent: 7 })).toBe("7% of another limit used");
    expect(separateLimitText({ used_percent: 7, window: "weekly", resets_in: "2d" })).toBe(
      "7% of another limit used · resets in 2\u00a0days",
    );
    expect(limitReached({ used_percent: 100 })).toBe(true);
    saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language: "ko" });
    expect(
      separateLimitText({ name: "Fable 5.1", used_percent: 100, window: "weekly", resets_in: "1d 2h" }),
    ).toBe("Fable 5.1 주간 한도 100% 사용 · 1일\u00a02시간 후 초기화");
  });
});

describe("outcomeNotice", () => {
  it("tells done, queued, still running and refused apart", () => {
    expect(outcomeNotice(answer({}), "Spare")).toBeUndefined();
    expect(outcomeNotice(answer({ outcome: "switched" }), "Spare")).toEqual({
      tone: "done",
      text: t("account.notice.switched", { account: "Spare" }),
    });
    expect(outcomeNotice(answer({ outcome: "scheduled" }), "Spare")?.tone).toBe("waiting");
    expect(outcomeNotice(answer({ outcome: "in_progress" }), "Spare")?.text).toBe(t("account.notice.inProgress"));
    expect(outcomeNotice(answer({ outcome: "refused", code: "busy", detail: "x" }), "Spare")).toEqual({
      tone: "error",
      text: t("account.refused.busy"),
    });
  });

  it("falls back to the computer's sentence for a code it does not know", () => {
    expect(refusalText("failed", "Could not switch the account: boom")).toBe("Could not switch the account: boom");
    expect(refusalText(null, null)).toBe(t("account.refused.unknown"));
  });

  // A press on the account that waits takes its switch back (#3902).
  it("says that the session stayed, and what an older computer could not do", () => {
    expect(outcomeNotice(answer({ outcome: "switched" }), "Spare", "Work")).toEqual({
      tone: "done",
      text: t("account.notice.stayed", { current: "Work", account: "Spare" }),
    });
    // A computer that can't take a switch back answers as for any press on the account in use.
    expect(outcomeNotice(answer({ outcome: "refused", code: "already_current", detail: "x" }), "Spare", "Work")).toEqual({
      tone: "error",
      text: t("account.refused.cannotCancel"),
    });
    // Its own sentence for a failure is about a switch, and in its own language.
    expect(outcomeNotice(answer({ outcome: "refused", code: "failed", detail: "Could not switch the account: x" }), "Spare", "Work")?.text)
      .toBe(t("account.refused.cancelFailed"));
    // Any other answer reads as it does for a switch.
    expect(outcomeNotice(answer({ outcome: "in_progress" }), "Spare", "Work")?.text).toBe(t("account.notice.inProgress"));
    expect(outcomeNotice(answer({ outcome: "refused", code: "session_missing", detail: "x" }), "Spare", "Work")?.text)
      .toBe(t("account.refused.sessionMissing"));
    expect(outcomeNotice(answer({ outcome: "refused", code: "busy", detail: "x" }), "Spare", "Work")?.text)
      .toBe(t("account.refused.busy"));
  });
});

describe("stayedAccount", () => {
  const work = { account_id: "acct-work", label: "Work", current: true, pending: false };
  const spare = { account_id: "acct-spare", label: "Spare", current: false, pending: true };
  const other = { account_id: "acct-other", label: "Other", current: false, pending: false };

  it("is the account in use for a press on the account that waits, and nothing for any other press", () => {
    expect(stayedAccount([work, spare, other], spare)).toBe(work);
    expect(stayedAccount([work, spare, other], other)).toBeUndefined();
    // No account in use is listed: the press is the switch it always was.
    expect(stayedAccount([spare, other], spare)).toBeUndefined();
  });

  it("asks the computer for the account in use, and for the pressed account otherwise", () => {
    const stay = accountPress([work, spare, other], spare);
    expect(stay.accountId).toBe("acct-work");
    expect(stay.notice(answer({ outcome: "switched" }))?.text)
      .toBe(t("account.notice.stayed", { current: "Work", account: "Spare" }));
    const move = accountPress([work, spare, other], other);
    expect(move.accountId).toBe("acct-other");
    // Taking a switch back asks for the same account as a switch to it would:
    // a press kept after an unknown outcome is never the other one's.
    const back = accountPress([spare, other, { ...work, current: false }], { ...work, current: false });
    expect(back.accountId).toBe(stay.accountId);
    expect(new Set([stay.key, move.key, back.key]).size).toBe(3);
    expect(accountPress([work, spare, other], spare).key).toBe(stay.key);
    expect(move.notice(answer({ outcome: "switched" }))?.text).toBe(t("account.notice.switched", { account: "Other" }));
  });
});

describe("retryKeepsPress", () => {
  /** Not knowing is not a refusal: a new name would restart the session again. */
  it("keeps the press name only when the outcome is unknown", () => {
    expect(retryKeepsPress(undefined)).toBe(true);
    expect(retryKeepsPress(answer({ outcome: "in_progress", code: "still_switching" }))).toBe(true);
    expect(retryKeepsPress(answer({ outcome: "refused", code: "screen_silent" }))).toBe(true);
    expect(retryKeepsPress(answer({ outcome: "refused", code: "busy" }))).toBe(false);
    expect(retryKeepsPress(answer({ outcome: "switched" }))).toBe(false);
  });
});

describe("outsideProjectName and project-account refusals (#4643)", () => {
  it("ignores absent, blank, or unknown non-string outside_project values", () => {
    expect(outsideProjectName({})).toBeUndefined();
    expect(outsideProjectName({ outside_project: null })).toBeUndefined();
    expect(outsideProjectName({ outside_project: "   " })).toBeUndefined();
    expect(outsideProjectName({ outside_project: { name: "Future" } as unknown as string })).toBeUndefined();
    expect(outsideProjectName({ outside_project: 42 as unknown as string })).toBeUndefined();
    expect(outsideProjectName({ outside_project: "  Client Portal  " })).toBe("Client Portal");
  });

  it("uses localized EN and KO words for project_accounts_not_allowed and unreadable refusals", () => {
    saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language: "en" });
    expect(
      refusalText("project_accounts_not_allowed", "raw server text", {
        project: "Client Portal",
        computer: "Studio",
      }),
    ).toBe("Not one of Client Portal's accounts. Switch in Dure on Studio.");
    expect(
      refusalText("project_accounts_unreadable", "raw server text", {
        project: "Client Portal",
        computer: "Studio",
      }),
    ).toBe(
      "Dure on Studio can't read Client Portal's accounts, so no agent can start there. Choose them again on that computer, under Settings → Agents.",
    );

    saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language: "ko" });
    expect(
      refusalText("project_accounts_not_allowed", "raw server text", {
        project: "Client Portal",
        computer: "Studio",
      }),
    ).toBe("Client Portal 프로젝트의 계정이 아닙니다. Studio의 Dure에서 전환하세요.");
    expect(refusalText("project_accounts_not_allowed", "Server detail")).toBe("Server detail");
  });

  it("Step B: validates confirm context, renders EN/KO descriptions and phone_not_allowed refusal, and re-asks on stale set (#4643)", async () => {
    const confirm = {
      agent_id: "agent-1",
      project_id: "project-1",
      project_name: "enterprise-billing-and-customer-portal-v2",
      set_tag: "v1:abc",
    };
    const choice: SessionAccountChoice = {
      account_id: "acct-personal",
      label: "personal",
      current: false,
      pending: false,
      outside_project: "enterprise-billing-and-customer-portal-v2",
      outside_project_confirm: confirm,
    };
    expect(outsideProjectConfirm(choice)).toEqual(confirm);
    expect(canConfirmOutsideProject(choice)).toBe(true);
    expect(canConfirmOutsideProject({ ...choice, signed_out: { since_ms: 1 } })).toBe(false);
    expect(
      outsideProjectConfirm({
        ...choice,
        outside_project_confirm: { ...confirm, project_id: " " },
      }),
    ).toBeUndefined();

    saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language: "en" });
    expect(accountConfirmCopy(choice, "claude-review")).toEqual({
      lead: "personal isn't one of enterprise-billing-and-customer-portal-v2's accounts. claude-review stays on it until you move it.",
      description:
        "The session restarts on personal and continues the same conversation.",
    });
    expect(
      accountConfirmCopy({ ...choice, outside_project: undefined, outside_project_confirm: undefined }, "claude-review"),
    ).toEqual({
      description:
        "The session restarts on personal and continues the same conversation. If it is working, the switch waits until it is idle.",
    });
    expect(refusalText("phone_not_allowed", "raw", { computer: "MacBook Pro" })).toBe(
      "This phone can't confirm this switch yet. In Dure on MacBook Pro, allow it under Settings → Phone, then switch again.",
    );
    expect(
      refusalText("project_accounts_other_app", "raw", {
        project: "Client Portal",
        computer: "MacBook Pro",
      }),
    ).toBe("Not one of Client Portal's accounts. Switch in Dure on MacBook Pro.");

    saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language: "ko" });
    expect(accountConfirmCopy(choice, "claude-review")).toEqual({
      lead: "personal 계정은 enterprise-billing-and-customer-portal-v2 프로젝트의 계정이 아닙니다. 직접 옮기기 전까지 claude-review 에이전트는 이 계정에 머뭅니다.",
      description:
        "세션이 personal 계정으로 다시 시작되고 같은 대화를 이어 갑니다.",
    });
    expect(
      accountConfirmCopy({ ...choice, outside_project: undefined, outside_project_confirm: undefined }, "claude-review"),
    ).toEqual({
      description:
        "세션이 personal 계정으로 다시 시작되고 같은 대화를 이어 갑니다. 작업 중이면 대기 상태가 될 때까지 기다렸다가 전환합니다.",
    });
    expect(refusalText("phone_not_allowed", "raw", { computer: "MacBook Pro" })).toBe(
      "이 휴대폰에서는 아직 이 전환을 확인할 수 없습니다. MacBook Pro의 Dure에서 설정 → 휴대폰으로 가서 허용한 뒤 다시 전환하세요.",
    );

    // When the project or set changed after the question, the phone re-reads
    // and opens the question anew with the new names without sending anything.
    saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language: "en" });
    const updatedChoice: SessionAccountChoice = {
      ...choice,
      outside_project: "Renamed Project",
      outside_project_confirm: { ...confirm, project_name: "Renamed Project", set_tag: "v1:def" },
    };
    const pressed = accountPress([choice], choice, { computer: "MacBook Pro" });
    expect(pressed.confirmOutsideProject).toEqual(confirm);
    const next = await resolveAccountSwitchAnswer({
      answer: answer({ outcome: "refused", code: "project_accounts_not_allowed" }),
      accounts: [choice],
      accountId: "acct-personal",
      confirmOutsideProject: pressed.confirmOutsideProject,
      notice: pressed.notice,
      reloadAccounts: async () => answer({ outcome: "listed", accounts: [updatedChoice] }),
    });
    expect(next.confirm).toEqual(updatedChoice);
    expect(next.notice).toBeUndefined();

    // When the account is now inside the project's set, re-open the plain
    // restart question without sending anything by itself.
    const nowInSetChoice: SessionAccountChoice = {
      account_id: "acct-personal",
      label: "personal",
      current: false,
      pending: false,
    };
    const nowInSetNext = await resolveAccountSwitchAnswer({
      answer: answer({ outcome: "refused", code: "project_accounts_not_allowed" }),
      accounts: [choice],
      accountId: "acct-personal",
      confirmOutsideProject: pressed.confirmOutsideProject,
      notice: pressed.notice,
      reloadAccounts: async () => answer({ outcome: "listed", accounts: [nowInSetChoice] }),
    });
    expect(nowInSetNext.confirm).toEqual(nowInSetChoice);
    expect(nowInSetNext.notice).toBeUndefined();
    // Once the account is in the set, the re-opened question keeps the wait sentence.
    expect(accountConfirmCopy(nowInSetNext.confirm!, "claude-review")).toEqual({
      description:
        "The session restarts on personal and continues the same conversation. If it is working, the switch waits until it is idle.",
    });

    // When the refreshed outside_project_confirm is identical to what was just
    // sent (for example an expired permit), do NOT re-open the same question;
    // show Step A's notice instead.
    const unchangedNext = await resolveAccountSwitchAnswer({
      answer: answer({ outcome: "refused", code: "project_accounts_not_allowed" }),
      accounts: [choice],
      accountId: "acct-personal",
      confirmOutsideProject: pressed.confirmOutsideProject,
      notice: pressed.notice,
      reloadAccounts: async () => answer({ outcome: "listed", accounts: [choice] }),
    });
    expect(unchangedNext.confirm).toBeUndefined();
    expect(unchangedNext.notice?.text).toBe(
      "Not one of enterprise-billing-and-customer-portal-v2's accounts. Switch in Dure on MacBook Pro.",
    );

    // When another computer's key is on the server, strip Step B confirmability
    // and show Step A's words.
    const otherAppNext = await resolveAccountSwitchAnswer({
      answer: answer({ outcome: "refused", code: "project_accounts_other_app" }),
      accounts: [choice],
      accountId: "acct-personal",
      confirmOutsideProject: pressed.confirmOutsideProject,
      notice: pressed.notice,
      reloadAccounts: async () => answer({ outcome: "listed", accounts: [] }),
    });
    expect(otherAppNext.confirm).toBeUndefined();
    expect(otherAppNext.accounts[0]?.outside_project_confirm).toBeNull();
    expect(otherAppNext.notice?.text).toBe(
      "Not one of enterprise-billing-and-customer-portal-v2's accounts. Switch in Dure on MacBook Pro.",
    );
  });
});

it("explains the keep even with a project context",()=>{
 saveSettingsPreferences({...DEFAULT_SETTINGS_PREFERENCES,language:"en"});
 expect(refusalText("project_accounts_not_allowed","Work is kept for notes.",{project:"cedar",computer:"studio"})).toBe("Work is kept for notes.");
 saveSettingsPreferences({...DEFAULT_SETTINGS_PREFERENCES,language:"ko"});
 expect(refusalText("project_accounts_not_allowed","Work is kept for notes.",{project:"cedar",computer:"studio"})).toBe("Work은(는) notes 프로젝트 전용입니다.");
});
