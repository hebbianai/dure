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

/** The next step for a code the phone could not decode. */
const OFFER_ERRORS = new Map([
  ["hub_offer_not_an_offer", "pairing.error.offerNotCode"],
  ["hub_offer_ssh_pairing", "pairing.error.offerSsh"],
  ["hub_offer_newer_version", "pairing.error.offerNewerVersion"],
  ["hub_offer_malformed", "pairing.error.offerUnreadable"],
]);

function worded(error: CommandError): Notice {
  const offer = OFFER_ERRORS.get(error.code);
  if (offer !== undefined) return { title: t(offer) };
  const copy = ERRORS[error.code];
  if (copy !== undefined) return { title: t(copy), detail: error.code };
  if (error.code === "hub_offer" || error.code.startsWith("hub_offer_")) {
    return { title: t("pairing.error.offerUnreadable") };
  }
  return { title: error.message, detail: error.code };
}

/** Preview only decodes the code, even when a newer backend names a failure differently. */
export function describeOfferError(error: unknown): Notice {
  if (!isCommandError(error)) return { title: String(error) };
  return { title: t(OFFER_ERRORS.get(error.code) ?? "pairing.error.offerUnreadable") };
}

export function describePairingError(error: unknown): Notice {
  return isCommandError(error) ? worded(error) : { title: String(error) };
}

/**
 * What to say about a computer that is now paired. Nothing when all of it
 * worked.
 *
 * Report an invitation failure here. Servers can also arrive later with
 * a computer's list. A missing list is temporary because the app keeps asking for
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

/** Only a redemption in this app run starts feedback. A background key request never does. */
export function createServerNotices() {
  /** `told`: failures whose notice was drawn. `named`: the servers in `notice`, with their names. */
  const pairings = new Map<string, { told: Set<string>; named: Map<string, string>; notice?: ToastModel }>();
  return {
    paired(probe: HubProbe) {
      if (probe.sent_server_key) pairings.set(probe.id, { told: new Set(), named: new Map() });
      else pairings.delete(probe.id);
    },
    /** What to draw after a computer's list. Read it only where a notice can be drawn. */
    read(probe: HubProbe, visible?: string | Notice): ToastModel | undefined {
      const pairing = pairings.get(probe.id);
      if (!pairing) return undefined;
      const up = visible !== undefined && visible === pairing.notice;
      // A notice that is up keeps the servers it told of.
      const named = new Map([...pairing.named].filter(([id]) => up && pairing.told.has(id)));
      for (const { id, label } of probe.failed_servers ?? []) if (!pairing.told.has(id)) named.set(id, label);
      if (!named.size || (up && named.size === pairing.named.size && [...named.keys()].every((id) => pairing.named.has(id))))
        return undefined;
      const computer = probe.box_label;
      const [server] = named.values();
      pairing.named = named;
      pairing.notice = {
        tone: "destructive",
        updateKey: probe.id,
        title: named.size === 1
          ? t("pairing.notice.serverAccessFailed", { server, computer })
          : t("pairing.notice.severalServerAccessFailed", { count: named.size, computer }),
      };
      return pairing.notice;
    },
    /** The notice was drawn. Until then, its servers are still to be told. */
    shown(notice: string | Notice) {
      for (const pairing of pairings.values())
        if (pairing.notice === notice) for (const id of pairing.named.keys()) pairing.told.add(id);
    },
  };
}
