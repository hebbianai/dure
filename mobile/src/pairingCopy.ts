/** What the phone says about how a pairing went. */

import { describeError, isCommandError } from "./commandError";
import { t } from "./i18n";
import type { HubProbe } from "./ipc";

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
  pairing_not_a_code: "pairing.error.notCode",
};

export function describePairingError(error: unknown): string {
  if (!isCommandError(error)) return describeError(error);
  const copy = ERRORS[error.code];
  return describeError(copy === undefined ? error : { ...error, message: t(copy) });
}

/** What a computer that is now paired could not do yet. Nothing when all of it worked. */
export function pairedNotice(probe: HubProbe): string | undefined {
  const notices: string[] = [];
  if (probe.list_error) {
    notices.push(
      t("pairing.notice.listUnread", { computer: probe.box_label, code: probe.list_error.code }),
    );
  }
  if (probe.direct_pairing_error) notices.push(describeError(probe.direct_pairing_error));
  const refused = probe.direct_pairing?.refused.length ?? 0;
  if (refused > 0) notices.push(t("이 기기가 쓸 수 없는 서버 {count}대", { count: refused }));
  return notices.length > 0 ? notices.join(" · ") : undefined;
}
