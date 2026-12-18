/**
 * What a full Host's own hub makes of the other sources' rows on its account
 * (#2247): pure, tested without Tauri.
 *
 * # A computer's row gives way, and nothing more
 *
 * A computer lists the sessions of the Hosts it reaches, so a phone paired
 * with the Host itself would list each of them twice. By what the computer
 * says of its boxes (`HeldAccounts.boxes`) its row is only ever hidden: while
 * the Host's own hub answers **with that session**. A hub that does not
 * answer, or whose list failed, or that does not list the session, hides
 * nothing, and a row the Host's hub never listed stays exactly as it is.
 *
 * # The computer's row stands in for the Host's
 *
 * Once the Host's hub stops answering, the computer's row takes the place of
 * the row it listed last: the same key, so the same place and group, never a
 * second row. It does too while the hub answers with the session but cannot
 * say its agent's state, as just after its backend started, and the computer
 * can: an approval the computer sees is never hidden behind a row that knows
 * of none.
 */

import {
  type HeldAccounts,
  type Holder,
  type HostAccount,
  type ListedBoxes,
  type RunsOn,
  heldRowKey,
} from "./hostAccounts";

/** A hub's session, as far as its account goes (`HubProbeSession`). */
interface Session extends RunsOn {
  readonly session_id: string;
  readonly box_id: string;
  readonly agent_chat?: boolean;
  readonly lifecycle: string;
  readonly presentation?: { readonly displayState?: string } | null;
}

/** What one hub listed last (`HubSessions`). */
interface Listing extends ListedBoxes {
  readonly hubId: string;
  readonly hubLabel: string;
  readonly reachable: boolean;
  readonly sessions: readonly Session[];
  /** For a full Host's own hub, the account it runs as. */
  readonly account?: HostAccount | null;
}

/** A session this phone's own SSH census read (`CensusRow`). */
interface ServerSession {
  readonly serverId: string;
  readonly session: { readonly session_id: string };
}

interface Sources {
  readonly census: readonly ServerSession[];
  readonly hubs: readonly Listing[];
  readonly held?: HeldAccounts;
}

export interface HostListing {
  /** The Host whose account `hub` reached the session as. A computer's word,
   *  also while that Host's hub lists no such session. */
  account(hub: Listing, session: Session): Holder | undefined;
  /** The Host whose row the hub's session is: its own, or one a computer
   *  lists too. */
  holder(hub: Listing, session: Session): Holder | undefined;
  /** The row gives way to another of the same session: a computer's to the
   *  Host's own, or the Host's to a computer's that knows its state. */
  hidden(hub: Listing, session: Session): boolean;
  /** The Hosts' hubs that answer with their sessions, by the hub id of each
   *  one's holder. */
  readonly serving: ReadonlySet<string>;
}

/** The lifecycle of a session that runs (`catalog::LIFECYCLE_READY`). */
const READY = "ready";

/** The box every hub calls itself by. */
const OWN_BOX = "this-laptop";

/** Whether the row says what its session does: its agent's state, or a
 *  lifecycle that is one, such as an ended session's. */
function statesIts(session: Session): boolean {
  return session.lifecycle !== READY || session.presentation?.displayState !== undefined;
}

/** What the Hosts' own hubs make of `sources`, decided once for a listing. */
export function hostListing({ census, hubs, held }: Sources): HostListing {
  /** The account a hub gives the session itself. */
  const named = (hub: Listing, session: Session): Holder | undefined => {
    if (hub.account)
      return held?.hubs.get(hub.hubId) ?? { hubId: hub.hubId, label: hub.hubLabel };
    // A chat agent's row is on the computer, wherever the agent runs.
    const box = session.agent_chat ? session.runs_on : session.box_id;
    return box ? held?.boxes.get(hub.hubId)?.get(box) : undefined;
  };
  /** By session id, the account one computer gives it. Home lists one
   *  session of two computers once, so it is the other's row too, where that
   *  one does not say whose it is: an older computer, or a box it could not
   *  read. */
  const given = new Map<string, Holder>();
  for (const hub of hubs) {
    if (hub.account) continue;
    for (const session of hub.sessions) {
      const holder = named(hub, session);
      if (holder && !given.has(session.session_id)) given.set(session.session_id, holder);
    }
  }
  const unsaid = (hub: Listing, session: Session): boolean =>
    session.agent_chat
      ? !session.runs_on
      : session.box_id !== OWN_BOX &&
        !hub.boxes?.some((box) => box.box_id === session.box_id);
  const account = (hub: Listing, session: Session): Holder | undefined =>
    named(hub, session) ??
    (!hub.account && unsaid(hub, session) ? given.get(session.session_id) : undefined);

  const serving = new Set<string>();
  /** The rows each Host's hub, or this phone's server there, listed last. */
  const listed = new Set<string>();
  /** Those a Host's hub answers with now, and whether it states them. */
  const answered = new Map<string, boolean>();
  /** Those an answering computer states the agent of. */
  const stated = new Set<string>();
  for (const hub of hubs) {
    for (const session of hub.sessions) {
      const holder = account(hub, session);
      if (!holder) continue;
      const key = heldRowKey(holder, session.session_id);
      if (hub.account) {
        listed.add(key);
        if (!hub.reachable) continue;
        answered.set(key, answered.get(key) || statesIts(session));
        serving.add(holder.hubId);
      } else if (hub.reachable && session.lifecycle === READY && statesIts(session)) {
        stated.add(key);
      }
    }
  }
  for (const { serverId, session } of census) {
    const holder = held?.servers.get(serverId);
    if (holder) listed.add(heldRowKey(holder, session.session_id));
  }
  return {
    account,
    holder(hub, session) {
      const holder = account(hub, session);
      return holder && listed.has(heldRowKey(holder, session.session_id)) ? holder : undefined;
    },
    hidden(hub, session) {
      const holder = account(hub, session);
      if (!holder) return false;
      const key = heldRowKey(holder, session.session_id);
      const states = answered.get(key);
      if (states === undefined) return false;
      const standsIn = !states && stated.has(key);
      return hub.account ? hub.reachable && standsIn : !standsIn;
    },
    serving,
  };
}
