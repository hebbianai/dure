/**
 * The account sheet a session row's menu opens (#287): which account the
 * session runs on, how much of its limits is left (a model's own weekly
 * window included, #723), and the accounts the paired computer would move it
 * to, each saying when no agent has run on it through Dure yet (#1325).
 *
 * A sheet over the list, like the info sheet: the list is where the person
 * returns once the switch is asked for. Choosing an account opens the
 * confirmation over the sheet — a switch restarts the session, and the
 * computer refuses one that was not confirmed. The account a switch waits
 * for says "Cancel switch" instead: one press takes that switch back, with
 * no question, since nothing restarts (#3902).
 *
 * Draws only. What each answer means is `accountSwitch.ts`; when to ask is
 * `app.ts`.
 */

import iconCheck from "./assets/icon-check.svg";
import iconHistory from "./assets/icon-history.svg";
import {
  type AccountNotice,
  accountConfirmCopy,
  accountName,
  canConfirmOutsideProject,
  limitReached,
  loginExpiryText,
  outsideProjectName,
  separateLimitText,
  signedOutSwitchText,
  signedOutText,
  stayedAccount,
  usageText,
} from "./accountSwitch";
import { renderConfirmDialog } from "./confirmDialog";
import { element, glyph, loader, sheetShell } from "./dom";
import { t } from "./i18n";
import type { SessionAccountChoice } from "./sessionAccountWire";
import "./accountSwitchView.css";

type AccountSheetStage =
  | { readonly kind: "loading" }
  | { readonly kind: "failed"; readonly message: string }
  | {
      readonly kind: "ready";
      readonly accounts: readonly SessionAccountChoice[];
      readonly notice?: AccountNotice;
      /** The switch is on its way; nothing else may be pressed. */
      readonly switching?: SessionAccountChoice;
      /** The account waiting for the person's confirmation. */
      readonly confirm?: SessionAccountChoice;
    };

/** The account sheet a row menu opened (#287). */
export interface AccountSheet {
  readonly rowKey: string;
  readonly sessionId: string;
  /** The paired computer whose catalog offered the switch. */
  readonly hubId: string;
  /** The row's title when the sheet opened: a switch may replace the session, and the sheet must still say what it was about. */
  readonly title: string;
  /** The session's project name, when known, for project-account refusal copy. */
  readonly projectName?: string;
  readonly provider?: string | null;
  readonly stage: AccountSheetStage;
  /**
   * The last switch sent. A retry after an answer that did not say what
   * happened sends the same name, so the computer reaches the switch already
   * running rather than restarting the session a second time.
   */
  readonly press?: { readonly key: string; readonly actionId: string; readonly keep: boolean };
}

export interface AccountSheetModel {
  /** The session's title, as the row shows it. */
  readonly session: string;
  readonly computer: string;
  /** The session's provider ID or display name, for signed-out copy. */
  readonly provider?: string | null;
  readonly stage: AccountSheetStage;
}

export interface AccountSheetActions {
  readonly dismiss: () => void;
  /** Ask the computer again after a failed read. */
  readonly reload: () => void;
  readonly choose: (choice: SessionAccountChoice) => void;
  /** Take back the switch that waits for `choice`. */
  readonly cancelSwitch: (choice: SessionAccountChoice) => void;
  readonly confirm: () => void;
  readonly cancelConfirm: () => void;
}

export function renderAccountSheet(model: AccountSheetModel, actions: AccountSheetActions): HTMLElement {
  const { host, panel } = sheetShell(t("account.sheetTitle"), actions.dismiss, "sheet--tray account-sheet");
  host.setAttribute("role", "dialog");
  host.setAttribute("aria-modal", "true");
  host.setAttribute("aria-label", t("account.sheetLabel", { title: model.session }));
  panel.append(element("p", "sheet__note", t("account.sheetNote", { session: model.session, computer: model.computer })));

  const { stage } = model;
  if (stage.kind === "loading") {
    const waiting = element("div", "account-sheet__waiting");
    waiting.append(loader(16), element("span", undefined, t("account.loading", { computer: model.computer })));
    panel.append(waiting);
  } else if (stage.kind === "failed") {
    panel.append(notice({ tone: "error", text: stage.message }));
    const retry = element("button", "pair-button pair-button--solid pair-button--block", t("account.reload"));
    retry.type = "button";
    retry.addEventListener("click", actions.reload);
    panel.append(retry);
  } else {
    if (stage.switching) {
      const waiting = element("div", "account-sheet__waiting");
      // A press on the account that waits takes its switch back.
      const line = stayedAccount(stage.accounts, stage.switching) ? "account.cancelling" : "account.switching";
      waiting.append(loader(16), element("span", undefined, t(line, { account: accountName(stage.switching) })));
      panel.append(waiting);
    } else if (stage.notice) {
      panel.append(notice(stage.notice));
    }
    panel.append(accountList(stage.accounts, model.provider, model.computer, stage.switching !== undefined, actions));
  }

  const close = element("button", "pair-button pair-button--ghost pair-button--block", t("common.close"));
  close.type = "button";
  close.addEventListener("click", actions.dismiss);
  panel.append(close);

  if (stage.kind === "ready" && stage.confirm) {
    const name = accountName(stage.confirm);
    const { lead, description } = accountConfirmCopy(stage.confirm, model.session);
    host.append(
      renderConfirmDialog(
        {
          title: t("account.confirm.title", { account: name }),
          ...(lead ? { lead } : {}),
          description,
          confirmLabel: t("account.confirm.action"),
        },
        { cancel: actions.cancelConfirm, confirm: actions.confirm },
      ),
    );
  }
  return host;
}

function notice(value: AccountNotice): HTMLElement {
  const line = element("p", `account-sheet__notice account-sheet__notice--${value.tone}`, value.text);
  line.setAttribute("role", value.tone === "error" ? "alert" : "status");
  return line;
}

/**
 * Current account first, under its own heading, then the rest. The current
 * row is not a button: choosing the account already in use asks the computer
 * for nothing, and a press that does nothing reads as a broken one. The
 * account a switch waits for is pressed to take that switch back.
 */
function accountList(
  accounts: readonly SessionAccountChoice[],
  provider: string | null | undefined,
  computer: string,
  locked: boolean,
  actions: Pick<AccountSheetActions, "choose" | "cancelSwitch">,
): HTMLElement {
  const list = element("div", "account-sheet__list");
  const current = accounts.filter((choice) => choice.current);
  const others = accounts.filter((choice) => !choice.current);
  if (current.length > 0) {
    list.append(element("h3", "account-sheet__heading", t("account.current")));
    for (const choice of current) list.append(accountRow(choice, provider, computer));
  }
  if (others.length > 0) {
    // Choices outside the project's allowed accounts sit last — except a
    // switch that already waits, which keeps its place and its own waiting
    // line so the person can still cancel it. When the computer supports Step
    // B confirmation (`outside_project_confirm`), an outside choice stays
    // pressable with only the first sentence; otherwise it is dimmed and
    // unpressable with Step A's full line.
    const isOutsideListedLast = (choice: SessionAccountChoice) =>
      outsideProjectName(choice) !== undefined &&
      !choice.pending &&
      stayedAccount(accounts, choice) === undefined;
    const inSet = others.filter((choice) => !isOutsideListedLast(choice));
    const outsideSet = others.filter(isOutsideListedLast);
    list.append(element("h3", "account-sheet__heading", t("account.switchTo")));
    for (const choice of [...inSet, ...outsideSet]) {
      const cancels = stayedAccount(accounts, choice) !== undefined;
      const outsideBlocked =
        isOutsideListedLast(choice) && !canConfirmOutsideProject(choice);
      const blockedSwitch = (Boolean(choice.signed_out) && !cancels) || outsideBlocked;
      const row = accountRow(
        choice,
        provider,
        computer,
        blockedSwitch ? undefined : () => (cancels ? actions.cancelSwitch : actions.choose)(choice),
        cancels,
        blockedSwitch,
      );
      if (row instanceof HTMLButtonElement) row.disabled = locked;
      list.append(row);
    }
  }
  return list;
}

function accountRow(
  choice: SessionAccountChoice,
  provider: string | null | undefined,
  computer: string,
  press?: () => void,
  cancels = false,
  dimmed = false,
): HTMLElement {
  const row = element(press ? "button" : "div", dimmed ? "account-sheet__row account-sheet__row--disabled" : "account-sheet__row");
  row.dataset.account = choice.account_id ?? "default";
  if (row instanceof HTMLButtonElement && press) {
    row.type = "button";
    row.addEventListener("click", press);
  }

  const copy = element("span", "account-sheet__copy");
  copy.append(element("span", "account-sheet__name", accountName(choice)));
  const outsideProject =
    !choice.current && !choice.pending && !cancels
      ? outsideProjectName(choice)
      : undefined;
  const confirmableOutside =
    outsideProject !== undefined && canConfirmOutsideProject(choice);
  if (outsideProject !== undefined && !confirmableOutside) {
    copy.append(
      detailLine(
        t("account.outsideProject", { project: outsideProject, computer }),
        "muted",
      ),
    );
  } else {
    if (confirmableOutside) {
      copy.append(
        detailLine(
          t("account.outsideProject.pressable", { project: outsideProject }),
          "muted",
        ),
      );
    }
    if (choice.signed_out) {
      if (choice.pending) {
        copy.append(detailLine(t("account.pendingWhenIdle"), "muted"));
      }
      const text = choice.current
        ? signedOutText(choice.signed_out, provider)
        : signedOutSwitchText(choice.signed_out, provider);
      copy.append(detailLine(text, choice.current ? "blocked" : "muted"));
    } else {
      const separate = choice.separate_limits ?? [];
      const general = usageText(choice.usage);
      const usage = general ?? t("account.usage.unknown");
      // An account with no limit over every model (Antigravity's) is described
      // by its separate limit alone, not by an "unknown" general line.
      if (choice.pending) copy.append(detailLine(t("account.pendingDetail", { usage }), limitReached(choice.usage) ? "limited" : "muted"));
      else if (general || separate.length === 0) copy.append(detailLine(usage, limitReached(choice.usage) ? "limited" : "muted"));
      for (const limit of separate) {
        copy.append(detailLine(separateLimitText(limit), limitReached(limit) ? "limited" : "muted"));
      }
      const expiry = loginExpiryText(choice.login_expires_at_ms);
      if (expiry) {
        copy.append(detailLine(expiry, choice.current ? "blocked" : "muted"));
      }
    }
    // A new session there may open on the provider's one-time notice, which
    // waits for a person. Only the computer's "no" says so.
    if (choice.agent_ran === false) {
      copy.append(detailLine(t("account.noAgentRanYet"), "muted"));
    }
  }
  row.append(copy);
  if (choice.current) row.append(glyph(iconCheck, 14, "account-sheet__mark"));
  // The row says what its press does, where the others say nothing: they switch.
  else if (cancels) row.append(element("span", "account-sheet__cancel", t("account.cancelSwitch")));
  else if (choice.pending) row.append(glyph(iconHistory, 14, "account-sheet__mark account-sheet__mark--pending"));
  return row;
}

/**
 * One muted line under the account's name: the general limit, then each
 * separate limit (a model's own weekly window), then whether no agent has run
 * on it yet. A full model limit marks its line only, since the account still
 * runs other models; a signed-out account in use takes the blocked tone.
 */
function detailLine(text: string, tone: "muted" | "limited" | "blocked"): HTMLElement {
  const line = element("span", "account-sheet__detail", text);
  if (tone === "limited") line.classList.add("account-sheet__detail--limited");
  else if (tone === "blocked") line.classList.add("account-sheet__detail--blocked");
  return line;
}
