/** What the phone says about how a pairing went. */

import { isCommandError } from "./commandError";
import { PHONE_OUTDATED } from "./hubs";
import { t } from "./i18n";
import type { CommandError, HubProbe } from "./ipc";
import type { Notice, ToastModel } from "./toast";

/**
 * The failures this app words itself, by the code Rust gave them.
 *
 * Anything else keeps the sentence that came with it: it names what went
 * wrong, such as the server that did not answer. A failure belongs here when
 * the person has something to do about it that they should read in their own
 * language.
 */
const ERRORS: Readonly<Record<string, string>> = {
  hub_offer_spent: "pairing.error.codeSpent",
  hub_store_too_many: "pairing.error.listFull",
  // This phone's secure store did not keep the pairing key. The store's own
  // sentence and status stay behind the code.
  identity_not_kept: "pairing.error.keyNotSaved",
  pairing_not_a_code: "pairing.error.notCode",
};

/** The sentence, and the code on a line of its own. */
function worded(error: CommandError): Notice {
  const copy = ERRORS[error.code];
  return { title: copy === undefined ? error.message : t(copy), detail: error.code };
}

export function describePairingError(error: unknown): Notice {
  return isCommandError(error) ? worded(error) : { title: String(error) };
}

/** The same on one line, for a screen that shows it inside its own form. */
export function describePairingErrorLine(error: unknown): string {
  const { title, detail } = describePairingError(error);
  return detail === undefined ? title : `${title} (${detail})`;
}

/**
 * What to say about a computer that is now paired. Nothing when all of it
 * worked.
 *
 * Servers that could not be added are a failure: nothing adds them later. A
 * session list that has not loaded is not one, because the app keeps asking for
 * it and Home says so too (`unreadHubs`). So a failure is said alone. A list
 * this version can't read only confirms the pairing: Home's update line says
 * what to do, and stays until it is done (`phoneUpdate.ts`).
 */
export function pairedNotice(probe: HubProbe): ToastModel | undefined {
  if (probe.direct_pairing_error) {
    return { tone: "destructive", ...worded(probe.direct_pairing_error) };
  }
  const refused = probe.direct_pairing?.refused.length ?? 0;
  if (refused > 0) {
    return { tone: "destructive", title: t("이 기기가 쓸 수 없는 서버 {count}대", { count: refused }) };
  }
  if (probe.list_error?.code === PHONE_OUTDATED) {
    return { tone: "neutral", title: t("pairing.notice.paired", { computer: probe.box_label }) };
  }
  if (probe.list_error) {
    return {
      tone: "neutral",
      title: t("pairing.notice.listUnread", { computer: probe.box_label }),
      detail: probe.list_error.code,
    };
  }
  return undefined;
}
