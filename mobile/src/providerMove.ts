/**
 * An agent going on with another provider, asked for from the phone (#2857):
 * what the sheet offers, and how it says each answer. The computer decides
 * where the agent can go and what the move does; this only words it.
 */

import { type AccountNotice, accountName, refusalText } from "./accountSwitch";
import { t } from "./i18n";
import type { ProviderMoveAnswer, ProviderMoveInput, ProviderMoveLogin, ProviderMoveOffer } from "./providerMoveWire";
import { phoneQueueProviderLabel } from "./workQueue";

/** The account sheet's section for the other provider. */
export type ProviderMoveSection =
  /** `rereading`: asked for again after an account switch, and locked until
   * the answer is in. */
  | { readonly kind: "offer"; readonly offer: ProviderMoveOffer; readonly rereading?: true }
  /** The accounts came, this list didn't: the person may ask again. */
  | { readonly kind: "failed" }
  | { readonly kind: "loading" };

/** What a press in that section asks for. */
export type ProviderMoveWish =
  | { readonly kind: "move"; readonly login: ProviderMoveLogin }
  | { readonly kind: "cancel" };

export const providerName = (id: string): string => phoneQueueProviderLabel(id) ?? id;

/** How long the accounts wait for this list, once they are there. */
export const SECOND_LIST_WAIT_MS = 3_000;

/** The section to draw with the accounts. A list that comes later moves no row:
 * the person asks for it again. */
export async function providerMoveSection(asked: Promise<ProviderMoveAnswer>, waitMs?: number): Promise<ProviderMoveSection | undefined> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    const answer = await (waitMs === undefined
      ? asked
      : Promise.race([
          asked,
          new Promise<undefined>((resolve) => {
            timer = setTimeout(() => resolve(undefined), waitMs);
          }),
        ]));
    // No login, nothing that waits and no reason: there is nothing to say.
    const offer = answer?.offer;
    if (offer) return offer.logins.length || offer.held || offer.waiting ? { kind: "offer", offer } : undefined;
    // The agent changed since the row was drawn: it can't go anywhere now, or
    // runs in a session the list hasn't told yet.
    if (answer?.code === "unsupported" || answer?.code === "session_missing") return undefined;
    return { kind: "failed" };
  } catch {
    return { kind: "failed" };
  } finally {
    clearTimeout(timer);
  }
}

/** The section after a press's answer. One that changed what waits, without
 * saying how it stands now, is asked for again rather than drawn as it was. */
export function moveSectionAfter(before: ProviderMoveSection, answer: ProviderMoveAnswer): ProviderMoveSection {
  if (answer.offer) return { kind: "offer", offer: answer.offer };
  return answer.outcome === "scheduled" || answer.outcome === "cancelled" ? { kind: "failed" } : before;
}

export function canGoOnWith(login: ProviderMoveLogin): boolean {
  return login.selectable === true;
}

/** The login a waiting move goes to. */
export function waitingLogin(offer: ProviderMoveOffer): ProviderMoveLogin | undefined {
  if (!offer.waiting) return undefined;
  const id = offer.waiting.account_id ?? null;
  return offer.logins.find((login) => (login.account_id ?? null) === id) ?? { account_id: id, unnamed: true };
}

/** Why the agent can't move at all, in place of the logins. */
export function heldText(offer: ProviderMoveOffer, computer: string): string | undefined {
  if (!offer.held) return undefined;
  return reasonText(offer, offer.held, computer) ?? reasonText(offer, "other_change", computer);
}

/** A reason the computer names with a word, in this phone's language. */
function reasonText(offer: ProviderMoveOffer, code: string | null | undefined, computer: string): string | undefined {
  const provider = providerName(offer.to_provider);
  switch (code) {
    case "plan":
      return t("move.held.plan", { provider, computer });
    case "other_change":
      return t("move.held.otherChange", { provider });
    case "at_limit":
      return t("move.reason.atLimit", { provider });
    case "folder_untrusted":
      return t("move.reason.folderUntrusted", { provider });
    case "still_working":
      return t("move.reason.stillWorking");
    case "not_waiting":
      return t("move.reason.notWaiting");
    default:
      return undefined;
  }
}

/** Why the last move that waited wasn't made. */
export function endedText(offer: ProviderMoveOffer, computer: string): string | undefined {
  const reason = reasonText(offer, offer.ended_code, computer) ?? offer.ended?.trim();
  return reason ? t("move.ended", { provider: providerName(offer.to_provider), reason }) : undefined;
}

export function moveConfirmCopy(offer: ProviderMoveOffer, login: ProviderMoveLogin): { readonly title: string; readonly description: string } {
  const provider = providerName(offer.to_provider);
  const after =
    offer.after === "goes_on" ? "move.confirm.goesOn" : offer.after === "waits_for_message" ? "move.confirm.waitsForMessage" : "move.confirm.whenTurnEnds";
  return {
    title: login.account_id ? t("move.confirm.title", { provider, account: accountName(login) }) : t("move.confirm.titleDefault", { provider }),
    description: t(after, { provider }),
  };
}

/** The request of a press, and `key`, which tells one press from another. */
export function movePress(offer: ProviderMoveOffer, wish: ProviderMoveWish): { key: string; input(sessionId: string, actionId: string): ProviderMoveInput } {
  if (wish.kind === "cancel") {
    const changeId = offer.waiting?.change_id ?? "";
    return {
      key: `move-cancel:${changeId}`,
      input: (sessionId, actionId) => ({ kind: "cancel", sessionId, actionId, agentId: offer.agent_id, changeId }),
    };
  }
  const accountId = wish.login.account_id ?? null;
  return {
    key: `move:${offer.from_provider}:${offer.to_provider}:${accountId ?? ""}`,
    input: (sessionId, actionId) => ({
      kind: "move",
      sessionId,
      actionId,
      agentId: offer.agent_id,
      fromProvider: offer.from_provider,
      toProvider: offer.to_provider,
      accountId,
    }),
  };
}

/** What the sheet says of the answer to a press. A move that waits says it in
 * its own section. An outcome this phone doesn't know is never a move made. */
export function moveNotice(offer: ProviderMoveOffer, wish: ProviderMoveWish, answer: ProviderMoveAnswer, session: string, computer: string): AccountNotice | undefined {
  const provider = providerName(offer.to_provider);
  const from = providerName(offer.from_provider);
  const reason = answer.outcome === "refused" ? moveRefusal(offer, answer, computer) : answer.detail?.trim() || t("move.refused.unknown");
  switch (answer.outcome) {
    case "moved":
      return { tone: "done", text: t("move.moved", { provider }) };
    case "scheduled":
      // A lost answer read again, after the turn ended: the move was made.
      if (answer.provider && answer.provider !== offer.from_provider) return moveNotice(offer, wish, { ...answer, outcome: "already_elsewhere" }, session, computer);
      if (answer.offer?.waiting) return undefined;
      // A lost answer read again: the move was cancelled or ended meanwhile.
      return answer.offer
        ? { tone: "done", text: t("move.stays", { name: session, provider: from }) }
        : { tone: "waiting", text: t("move.waits", { provider }) };
    case "cancelled":
      return { tone: "done", text: t("move.stays", { name: session, provider: from }) };
    case "in_progress":
      return { tone: "waiting", text: t("move.stillMoving", { provider }) };
    case "already_elsewhere":
      return {
        tone: "done",
        text:
          !answer.provider || answer.provider === offer.to_provider
            ? t("move.alreadyThere", { provider })
            : t("move.elsewhere", { provider: providerName(answer.provider) }),
      };
    default:
      return { tone: "error", text: wish.kind === "cancel" ? reason : t("move.failed", { provider, reason }) };
  }
}

/** The account switch's words for what the hub itself refuses; the computer's
 * own sentence for the rest. */
function moveRefusal(offer: ProviderMoveOffer, answer: ProviderMoveAnswer, computer: string): string {
  const detail = answer.detail?.trim();
  switch (answer.code) {
    case "account_missing":
    case "session_missing":
    case "screen_unreachable":
    case "screen_silent":
      return refusalText(answer.code, null);
    case "phone_not_allowed":
      return refusalText(answer.code, null, { computer });
    default:
      return reasonText(offer, answer.code, computer) ?? (detail || t("move.refused.unknown"));
  }
}

/** Whether another press on the same login is the same press: the computer
 * didn't say what came of it, so the move may be running. */
export function moveRetryKeepsPress(answer: ProviderMoveAnswer): boolean {
  return answer.outcome === "in_progress" || answer.code === "screen_silent" || answer.code === "screen_unreachable";
}
