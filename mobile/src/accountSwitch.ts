/**
 * A session's provider account, seen from the phone (#287). Tauri/DOM 없이
 * 시험된다.
 *
 * # Who decides
 *
 * The paired computer. Its account selector owns which account a session is
 * on, what a switch does (restart on the same conversation, or wait until
 * the session is idle), and the usage it shows. This file only decides what the
 * phone may offer — a switch only where the computer said it can perform one
 * — and how to say each answer.
 *
 * # Why the offer comes from the catalog
 *
 * `presentation.account` is present only when the computer answers account
 * requests for that session. An older computer never sends it, so the phone
 * never offers a switch that computer would close the connection on.
 */

import { rawDurationIn } from "@/lib/ui/compactDuration";
import {
  formatLoginExpiry,
  formatSignedOutDetail,
  parseSignedOutDetail,
} from "@/lib/usage/signedOutDetail";
import type { RowRoute } from "./allSessions";
import { currentLanguage, t } from "./i18n";
import type { HubProbeSession } from "./ipc";
import type {
  OutsideProjectConfirm,
  SessionAccountChoice,
  SessionAccountOutcome,
  SessionAccountSeparateLimit,
  SessionAccountSignedOut,
  SessionAccountUsage,
} from "./sessionAccountWire";

/** An account request names only the session ID on its computer. Prefer
 * the first reachable route where that ID identifies this row alone. */
export function accountHub(routes: readonly RowRoute[]): RowRoute | undefined {
  return routes.find(({ hub, session, unique }) => hub.reachable && unique && session.presentation?.account);
}

/** The most of an unnamed login's id its name shows. */
const SHORT_ID_CHARACTERS = 12;

/** An account's name: the default account has none of its own, and a login
 * nothing names is called so, with its id. */
export function accountName(
  account: Pick<SessionAccountChoice, "label" | "account_id" | "unnamed">,
): string {
  const id = account.account_id;
  if (account.unnamed && id) {
    return t("account.unnamed", {
      id: id.length > SHORT_ID_CHARACTERS ? `${id.slice(0, SHORT_ID_CHARACTERS - 1)}…` : id,
    });
  }
  const named = account.label?.trim();
  return named ? named : t("account.default");
}

/**
 * The info sheet's account line: the current account, and the one a waiting
 * switch will move to once the session is idle.
 */
export function accountSummaryText(session: HubProbeSession): string | undefined {
  const account = session.presentation?.account;
  if (!account) return undefined;
  const current = accountName(account);
  return account.pending
    ? t("account.summaryPending", { current, next: accountName(account.pending) })
    : current;
}

/**
 * The computer's compact duration (`3h 40m`) in this phone's words.
 *
 * A token this build does not know is shown as it came: the computer's
 * number is still better than nothing, and nothing would read as "no reset".
 */
export function durationText(compact: string): string {
  // Non-breaking spaces keep "3 hr 40 min" on one line.
  return rawDurationIn(currentLanguage(), compact).replace(/ /g, "\u00a0");
}

function withReset(used: string, resetsIn: string | null | undefined): string {
  const resets = resetsIn?.trim();
  return resets ? t("account.usage.withReset", { usage: used, reset: durationText(resets) }) : used;
}

/** "Signed out since 10:41 PM. Claude refused the sign-in." */
export function signedOutText(
  signedOut: SessionAccountSignedOut | { sinceMs?: number | null; lastSeen?: string | null } | null | undefined,
  provider?: string | null,
  nowMs?: number,
): string {
  return formatSignedOutDetail(parseSignedOutDetail(signedOut), {
    provider,
    locale: currentLanguage(),
    nowMs,
    translate: t,
  });
}

/** Signed-out detail for an account under "Switch to", ending with guidance to sign in on the computer. */
export function signedOutSwitchText(
  signedOut: SessionAccountSignedOut | null | undefined,
  provider?: string | null,
  nowMs?: number,
): string {
  const base = signedOutText(signedOut, provider, nowMs);
  const status = /[.。!?]$/.test(base) ? base : `${base}.`;
  return t("account.signedOut.switchHint", { status });
}

/** "Sign-in ends January 3" once within a week, else null. */
export function loginExpiryText(
  expiresAtMs: number | null | undefined,
  nowMs?: number,
): string | null {
  return formatLoginExpiry(expiresAtMs, {
    locale: currentLanguage(),
    nowMs,
    translate: t,
  });
}

/** "92% of the 5-hour limit used · resets in 1h 20m". */
export function usageText(usage: SessionAccountUsage | null | undefined): string | undefined {
  if (!usage) return undefined;
  const used = t(usage.window === "weekly" ? "account.usage.weekly" : "account.usage.fiveHour", {
    percent: usage.used_percent,
  });
  return withReset(used, usage.resets_in);
}

const SEPARATE_LIMIT_KEYS = {
  weekly: "account.usage.separateWeekly",
  five_hour: "account.usage.separateFiveHour",
} as const;

/**
 * "100% of the Fable 5.1 weekly limit used · resets in 1d 2h": one model's own
 * limit, under the provider's name for it. A limit it gave no name to show is
 * "another limit", whatever its window.
 */
export function separateLimitText(limit: SessionAccountSeparateLimit): string {
  const name = limit.name?.trim();
  const text = !name
    ? t("account.usage.another", { percent: limit.used_percent })
    : t(limit.window ? SEPARATE_LIMIT_KEYS[limit.window] : "account.usage.separate", {
        percent: limit.used_percent,
        name,
      });
  return withReset(text, limit.resets_in);
}

/** At or past this, the account is at its limit for the window shown. */
const LIMIT_REACHED_PERCENT = 100;

/**
 * Whether a reading is at its limit. For a separate limit, that is one model's
 * budget: the account may still run other models, so only that line says so.
 */
export function limitReached(
  usage: SessionAccountUsage | SessionAccountSeparateLimit | null | undefined,
): boolean {
  return usage != null && usage.used_percent >= LIMIT_REACHED_PERCENT;
}

/** The id a choice is selected by: null for the default account. */
export function choiceId(choice: SessionAccountChoice): string | null {
  return choice.account_id ?? null;
}

/** The project name when the computer marked this account outside the
 * session's project's allowed accounts. Absent or unknown values return
 * undefined so an unfamiliar value never dims or hides an account. */
export function outsideProjectName(
  choice: Pick<SessionAccountChoice, "outside_project">,
): string | undefined {
  if (typeof choice.outside_project !== "string") return undefined;
  const trimmed = choice.outside_project.trim();
  return trimmed.length > 0 ? trimmed : undefined;
}

/** Validated confirmation context for a Step B confirmed outside-project
 * switch. Absent or malformed values return undefined so the choice falls
 * back safely to unpressable Step A copy. */
export function outsideProjectConfirm(
  choice: Pick<SessionAccountChoice, "outside_project" | "outside_project_confirm">,
): OutsideProjectConfirm | undefined {
  if (outsideProjectName(choice) === undefined) return undefined;
  const raw = choice.outside_project_confirm;
  if (!raw || typeof raw !== "object") return undefined;
  const clean = (value: unknown) =>
    typeof value === "string" && value.trim().length > 0 ? value.trim() : undefined;
  const agent_id = clean(raw.agent_id);
  const project_id = clean(raw.project_id);
  const project_name = clean(raw.project_name);
  const set_tag = clean(raw.set_tag);
  if (!agent_id || !project_id || !project_name || !set_tag) return undefined;
  return { agent_id, project_id, project_name, set_tag };
}

/** True when an outside-project account can be confirmed from this phone. */
export function canConfirmOutsideProject(choice: SessionAccountChoice): boolean {
  return !choice.signed_out && outsideProjectConfirm(choice) !== undefined;
}

/** Confirmation dialog copy: places the desktop's outside-project sentence
 * in its own leading paragraph when switching outside the project's accounts,
 * with the immediate restart description (no idle-wait promise, since an
 * overridden switch never queues behind a running turn) below it. */
export function accountConfirmCopy(
  choice: SessionAccountChoice,
  agentName: string,
): { readonly lead?: string; readonly description: string } {
  const account = accountName(choice);
  const project = outsideProjectName(choice);
  if (project === undefined) {
    return { description: t("account.confirm.description", { account }) };
  }
  return {
    lead: t("account.confirm.outsideProject", {
      account,
      project,
      agent: agentName,
    }),
    description: t("account.confirm.descriptionImmediate", { account }),
  };
}

function sameOutsideConfirm(
  a: OutsideProjectConfirm | undefined,
  b: OutsideProjectConfirm | undefined,
): boolean {
  return (
    a !== undefined &&
    b !== undefined &&
    a.agent_id === b.agent_id &&
    a.project_id === b.project_id &&
    a.project_name === b.project_name &&
    a.set_tag === b.set_tag
  );
}

/** Strips Step B confirmability from outside-project rows when a remote server
 * refuses because it goes by another computer's key. */
function withoutOutsideProjectConfirm(
  accounts: readonly SessionAccountChoice[],
): SessionAccountChoice[] {
  return accounts.map((choice) =>
    choice.outside_project_confirm ? { ...choice, outside_project_confirm: null } : choice,
  );
}

/** Picks the refreshed choice to re-open the confirmation dialog for when the
 * project or its account set changed after the person read the list. Returns
 * undefined if the account is gone, current, pending, signed out, or no longer
 * confirmable on the phone. */
function refreshedChoiceToReask(
  accounts: readonly SessionAccountChoice[],
  accountId: string | null,
): SessionAccountChoice | undefined {
  const match = accounts.find((choice) => choiceId(choice) === accountId);
  if (!match || match.current || match.pending || match.signed_out) return undefined;
  if (outsideProjectName(match) !== undefined && !canConfirmOutsideProject(match)) {
    return undefined;
  }
  return match;
}

/** Only a replacement list can change which session a press belongs to. */
function accountList({ accounts, session_id }: SessionAccountOutcome) {
  return { accounts, ...(accounts.length && session_id ? { sessionId: session_id } : {}) };
}

/** Resolves the sheet's next ready state after a switch answer. On a stale
 * outside-project refusal (`project_accounts_not_allowed`), reads the list
 * again and re-opens the question with the new names without sending anything
 * by itself (#4643 Step B). */
export async function resolveAccountSwitchAnswer(input: {
  readonly answer: SessionAccountOutcome;
  readonly accounts: readonly SessionAccountChoice[];
  readonly accountId: string | null;
  readonly confirmOutsideProject?: OutsideProjectConfirm;
  readonly notice: (answer: SessionAccountOutcome) => AccountNotice | undefined;
  readonly reloadAccounts: () => Promise<SessionAccountOutcome>;
}): Promise<{
  readonly sessionId?: string;
  readonly accounts: readonly SessionAccountChoice[];
  readonly confirm?: SessionAccountChoice;
  readonly notice?: AccountNotice;
}> {
  const { answer, accounts, accountId, confirmOutsideProject, notice, reloadAccounts } = input;
  if (
    answer.outcome === "refused" &&
    answer.code === "project_accounts_not_allowed" &&
    confirmOutsideProject !== undefined
  ) {
    try {
      const refreshed = await reloadAccounts();
      if (refreshed.outcome !== "refused") {
        const reask = refreshedChoiceToReask(refreshed.accounts, accountId);
        // Re-open the question only if the account is now in the set or its
        // confirmation facts changed since what was sent; otherwise show Step
        // A's notice instead of looping on the same question.
        const changed =
          reask !== undefined &&
          (outsideProjectName(reask) === undefined ||
            !sameOutsideConfirm(outsideProjectConfirm(reask), confirmOutsideProject));
        if (changed) return { ...accountList(refreshed), confirm: reask };
        return { ...accountList(refreshed), notice: notice(answer) };
      }
    } catch {
      // Fall through to the computer's refusal when re-reading fails.
    }
    return { accounts, notice: notice(answer) };
  }
  if (answer.outcome === "refused" && answer.code === "project_accounts_other_app") {
    return { accounts: withoutOutsideProjectConfirm(accounts), notice: notice(answer) };
  }
  return {
    ...(answer.outcome !== "refused" && answer.accounts.length ? accountList(answer) : { accounts }),
    notice: notice(answer),
  };
}

/** A notice the sheet shows above the list, and how it is drawn. */
export interface AccountNotice {
  readonly tone: "done" | "waiting" | "error";
  readonly text: string;
}

/**
 * The account the session stays on when the person presses `choice`, the
 * account a switch waits for (#3902). That press is the way back: it asks
 * the computer for the account the session runs on, which takes the waiting
 * switch out and restarts nothing. Nothing for any other press.
 */
export function stayedAccount(
  accounts: readonly SessionAccountChoice[],
  choice: SessionAccountChoice,
): SessionAccountChoice | undefined {
  return choice.pending ? accounts.find((account) => account.current) : undefined;
}

/** Context for localized refusal messages that name the computer and project. */
export interface AccountOutcomeContext {
  readonly computer?: string;
  readonly project?: string;
}

/**
 * A press on `choice` that is sent: the account the computer is asked for,
 * what the sheet says of its answer, and `key`, which tells one press from
 * another. A press after an unknown outcome keeps its name only under the
 * same key: taking a switch back and switching to the account it stays on
 * ask for the same account, and neither may get the other's answer.
 */
export function accountPress(
  accounts: readonly SessionAccountChoice[],
  choice: SessionAccountChoice,
  context?: AccountOutcomeContext,
): {
  accountId: string | null;
  key: string;
  confirmOutsideProject?: OutsideProjectConfirm;
  notice: (answer: SessionAccountOutcome) => AccountNotice | undefined;
} {
  const stays = stayedAccount(accounts, choice);
  const accountId = choiceId(stays ?? choice);
  const confirmOutsideProject = stays ? undefined : outsideProjectConfirm(choice);
  const project = outsideProjectName(choice) ?? context?.project;
  const outcomeContext = context || project ? { ...context, ...(project ? { project } : {}) } : undefined;
  return {
    accountId,
    key: `${stays ? "stay" : "switch"}:${accountId ?? ""}`,
    ...(confirmOutsideProject ? { confirmOutsideProject } : {}),
    notice: (answer) => outcomeNotice(answer, accountName(choice), stays && accountName(stays), outcomeContext),
  };
}

/**
 * What the sheet says after an answer. A read says nothing: the list is the
 * answer. Every refusal code the computer can send is named here, so a new
 * code falls back to the computer's own sentence rather than to silence.
 *
 * `target` is the account that was pressed. `stays` is the account the
 * session keeps when that press took a waiting switch back.
 */
export function outcomeNotice(
  answer: SessionAccountOutcome,
  target: string,
  stays?: string,
  context?: AccountOutcomeContext,
): AccountNotice | undefined {
  if (stays !== undefined) {
    if (answer.outcome === "switched") {
      return { tone: "done", text: t("account.notice.stayed", { current: stays, account: target }) };
    }
    // Only a computer that can't take a switch back answers this to that press.
    if (answer.outcome === "refused" && answer.code === "already_current") {
      return { tone: "error", text: t("account.refused.cannotCancel") };
    }
    // The computer's own sentence for a failure is about a switch.
    if (answer.outcome === "refused" && answer.code === "failed") {
      return { tone: "error", text: t("account.refused.cancelFailed") };
    }
    // Anything else is about the account the computer was asked for.
    return outcomeNotice(answer, stays, undefined, context);
  }
  switch (answer.outcome) {
    case "listed":
      return undefined;
    case "switched":
      return { tone: "done", text: t("account.notice.switched", { account: target }) };
    case "scheduled":
      return { tone: "waiting", text: t("account.notice.scheduled", { account: target }) };
    case "in_progress":
      return { tone: "waiting", text: t("account.notice.inProgress") };
    case "refused":
      return { tone: "error", text: refusalText(answer.code, answer.detail, context) };
  }
}

const REFUSALS: Readonly<Record<string, string>> = {
  busy: "account.refused.busy",
  account_missing: "account.refused.accountMissing",
  already_current: "account.refused.alreadyCurrent",
  session_missing: "account.refused.sessionMissing",
  unsupported: "account.refused.unsupported",
  screen_unreachable: "hub.refused.screenUnreachable",
  screen_silent: "account.refused.screenSilent",
};

export function refusalText(
  code: string | null,
  detail: string | null,
  context?: AccountOutcomeContext,
): string {
  const kept = code === "project_accounts_not_allowed" && detail?.match(/^(.+) is kept for (.+)\.$/);
  if (kept) {
    return kept[1] === "default"
      ? t("account.keptForDefault", { projects: kept[2] })
      : t("account.keptFor", { account: kept[1], projects: kept[2] });
  }
  if (code === "phone_not_allowed" && context?.computer) {
    return t("account.refused.phoneNotAllowed", { computer: context.computer });
  }
  if (
    (code === "project_accounts_not_allowed" || code === "project_accounts_other_app") &&
    context?.project &&
    context?.computer
  ) {
    return t("account.outsideProject", { project: context.project, computer: context.computer });
  }
  if (code === "project_accounts_unreadable" && context?.project && context?.computer) {
    return t("new.projectAccounts.unreadable", { project: context.project, computer: context.computer });
  }
  const key = code ? REFUSALS[code] : undefined;
  if (key) return t(key);
  return detail?.trim() || t("account.refused.unknown");
}

/**
 * Whether pressing again after this answer is the same press.
 *
 * When the computer did not say what happened — the answer was lost, it
 * stopped watching, or it never answered — the switch may be running. A new
 * name would read as a second press and restart the session again.
 */
const UNKNOWN_OUTCOME_CODES = new Set(["screen_silent", "screen_unreachable", "still_switching"]);

export function retryKeepsPress(answer: SessionAccountOutcome | undefined): boolean {
  if (answer === undefined) return true;
  return answer.outcome === "in_progress" || (answer.code !== null && UNKNOWN_OUTCOME_CODES.has(answer.code));
}
