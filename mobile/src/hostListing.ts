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
 * second row. While the hub answers with the session, one row shows still,
 * from whichever side can say what the agent does, the Host first; and an
 * approval or a question that only the computer sees, as just after the Host's
 * backend started, is never behind a row that knows of none.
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
interface Listing<More = object> extends ListedBoxes {
  readonly hubId: string;
  readonly hubLabel: string;
  readonly reachable: boolean;
  readonly sessions: readonly (Session & More)[];
  /** For a full Host's own hub, the account it runs as. */
  readonly account?: HostAccount | null;
}

/** A session this phone's own SSH census read (`CensusRow`). */
interface ServerSession {
  readonly serverId: string;
  readonly session: { readonly session_id: string };
}

/** What a listing is made of, as far as accounts go; `More` is what else a
 *  reader wants of each hub's session. */
export interface HostSources<More = object> {
  readonly census: readonly ServerSession[];
  readonly hubs: readonly Listing<More>[];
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
   *  Host's own, or the Host's to a computer's that knows more of it. */
  hidden(hub: Listing, session: Session): boolean;
  /** The Hosts' hubs that answer with their sessions, by the hub id of each
   *  one's holder. */
  readonly serving: ReadonlySet<string>;
}

/** The lifecycle of a session that runs (`catalog::LIFECYCLE_READY`). */
const READY = "ready";

/** The box every hub calls itself by. */
export const OWN_BOX = "this-laptop";

/** The states that wait for the person: an approval, or a question, as which
 *  a sign-in reaches the phone too. */
const WAITS: ReadonlySet<string> = new Set(["blocked", "input"]);

/** How much a row says of its session: that a person is waited for, else what
 *  its agent does, or a lifecycle that says it, else nothing. */
const SAYS = { nothing: 0, state: 1, wait: 2 } as const;

/** An ended session waits for nobody. A chat agent's row is always ready, and
 *  says so by its state. */
function ended(session: Session): boolean {
  return session.lifecycle !== READY || session.presentation?.displayState === "exited";
}

function says(session: Session): number {
  if (ended(session)) return SAYS.state;
  const state = session.presentation?.displayState;
  // A computer says `unknown` of an agent it can't observe.
  if (state === undefined || state === "unknown") return SAYS.nothing;
  return WAITS.has(state) ? SAYS.wait : SAYS.state;
}

/** What the Hosts' own hubs make of `sources`, decided once for a listing. */
export function hostListing({ census, hubs, held }: HostSources): HostListing {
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
  const unsaid = (hub: Listing, session: Session): boolean => {
    const box = session.agent_chat ? session.runs_on : session.box_id;
    // A chat agent of an older computer, which doesn't say where it runs.
    if (!box) return session.agent_chat === true;
    return box !== OWN_BOX && !hub.boxes?.some((named) => named.box_id === box);
  };
  const account = (hub: Listing, session: Session): Holder | undefined =>
    named(hub, session) ??
    (!hub.account && unsaid(hub, session) ? given.get(session.session_id) : undefined);

  const serving = new Set<string>();
  /** The rows each Host's hub, or this phone's server there, listed last. */
  const listed = new Set<string>();
  /** What a Host's hub that answers says of those it lists now, and whether
   *  it lists one as ended. */
  const answered = new Map<string, { says: number; ended: boolean }>();
  /** The answering computer that says the most of each, the first of those
   *  that say as much. */
  const told = new Map<string, { hubId: string; says: number }>();
  for (const hub of hubs) {
    for (const session of hub.sessions) {
      const holder = account(hub, session);
      if (!holder) continue;
      const key = heldRowKey(holder, session.session_id);
      if (hub.account) {
        listed.add(key);
        if (!hub.reachable) continue;
        const before = answered.get(key);
        answered.set(key, {
          says: Math.max(before?.says ?? SAYS.nothing, says(session)),
          ended: before?.ended || ended(session),
        });
        serving.add(holder.hubId);
      } else if (hub.reachable) {
        const more = ended(session) ? SAYS.nothing : says(session);
        if (more > (told.get(key)?.says ?? -1)) told.set(key, { hubId: hub.hubId, says: more });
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
      if (!listed.has(key)) return false;
      const own = answered.get(key);
      const computer = told.get(key);
      const standsIn = !own || (!own.ended && (computer?.says ?? SAYS.nothing) > own.says);
      if (hub.account) return own !== undefined && hub.reachable && standsIn;
      // Of several computers, the one that says the most: never the one that
      // knows of no approval another sees.
      return !standsIn || (computer !== undefined && computer.hubId !== hub.hubId);
    },
    serving,
  };
}
