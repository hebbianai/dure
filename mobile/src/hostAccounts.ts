/**
 * Which rows are a full Host's account (#2247). Pure, tested without Tauri.
 *
 * A full Host's own hub runs as one account: the user and the host keys its
 * code named (`dure-hub:5`), as the computer that drew it checked them. This
 * phone tells that account's rows from another machine's by it, and never by
 * what a hub says of itself: a Host's hub names its own box `this-laptop`, as
 * every hub does.
 *
 * - A row the Host's hub lists is that account's.
 * - A row this phone's own SSH census lists is that account's when this phone
 *   logs in to that server as the account's user, at one of its host keys
 *   (`sameAccount`, the rule `crates/dure-hub-protocol` keeps too, both held
 *   to `testdata/host-accounts-v1.json`).
 * - A row a computer lists is that account's when the computer says it reached
 *   the row's box as the account's user and verified one of its host keys
 *   there (Rust `HubBox`). What a computer says so only ever hides its own row
 *   (`hostListing.ts`).
 *
 * Such a row is keyed by the Host's hub and its session (`heldRowKey`), so no
 * other source's row, nor another hub's word about it, is ever taken for it.
 *
 * A Host set up again has a new hub, and this phone keeps the old pairing
 * until the person removes it. Both are one account: the first hub by id
 * stands for it, so its rows are listed once whichever hub answers, under the
 * name of the one that does.
 */

/** Rust `HostMachine`: the account a full Host's own hub runs as, as its
 *  code named it. */
export interface HostAccount {
  readonly user: string;
  readonly host_key_fingerprints: readonly string[];
}

/** Rust `HubBox`: a box a computer read rows from, its display name in the
 *  desktop app (#2690), and the account it reached the box as. */
interface HostBox extends HostAccount {
  readonly box_id: string;
  readonly box_label?: string;
}

/** What a computer's listing says of its boxes, beside its sessions
 *  (`HubProbe`), with what it last said of one it could not read now (Rust
 *  `hub_store::learn`). Missing from older computers. */
export interface ListedBoxes {
  readonly boxes?: readonly HostBox[];
}

/** Where a computer's chat agent runs: the box's id, when it runs on one
 *  (Rust `HubChatSession::runs_on`). Its row is on the computer itself. */
export interface RunsOn {
  readonly runs_on?: string | null;
}

/** A paired hub, as far as its account goes (`HubRow`). */
interface Hub {
  readonly id: string;
  readonly account?: HostAccount | null;
}

/** One of this phone's SSH servers, as far as its account goes (`ServerRow`). */
interface Server {
  readonly id: string;
  readonly username: string;
  readonly host_key_fingerprint: string;
}

/** What a hub this phone asked listed last (`HubSessions`). */
interface Listed extends ListedBoxes {
  readonly hubId: string;
  readonly reachable?: boolean;
  /** For a full Host's own hub, the account it runs as. */
  readonly account?: HostAccount | null;
}

/** The Host's hub whose account a row is on: its id and its name. */
export interface Holder {
  readonly hubId: string;
  readonly label: string;
}

/** The accounts of the Hosts whose own hub this phone is paired with, and what
 *  each other source reaches as one of them. */
export interface HeldAccounts {
  /** By a Host's own hub's id. */
  readonly hubs: ReadonlyMap<string, Holder>;
  /** By the id of one of this phone's SSH servers. */
  readonly servers: ReadonlyMap<string, Holder>;
  /** By a computer's hub id, then by its box's id. */
  readonly boxes: ReadonlyMap<string, ReadonlyMap<string, Holder>>;
}

/** Whether logging in as `user` at a machine whose pinned host key is
 *  `hostKeyFingerprint` reaches `account`. */
export function sameAccount(
  account: HostAccount,
  user: string,
  hostKeyFingerprint: string,
): boolean {
  return (
    account.user === user &&
    hostKeyFingerprint !== "" &&
    account.host_key_fingerprints.includes(hostKeyFingerprint)
  );
}

/**
 * Which Host's own hub holds each source's account: the first hub by id whose
 * account it reaches. What no Host's hub holds is left out.
 */
export function heldAccounts<H extends Hub>(
  hubs: readonly H[],
  servers: readonly Server[],
  listings: readonly Listed[],
  label: (hub: H) => string,
): HeldAccounts {
  const hosts = hubs
    .filter((hub): hub is H & { account: HostAccount } => Boolean(hub.account))
    .sort((left, right) => left.id.localeCompare(right.id));
  const firstOf = (reached: HostAccount) =>
    hosts.find((hub) =>
      reached.host_key_fingerprints.some((key) => sameAccount(hub.account, reached.user, key)),
    );
  /** How much a hub's name is worth: it answers, it did before, or neither. */
  const heard = (hub: H) => {
    const listing = listings.find((each) => each.hubId === hub.id);
    return listing ? (listing.reachable ? 2 : 1) : 0;
  };
  const names = new Map<string, H>();
  for (const hub of hosts) {
    const first = firstOf(hub.account) ?? hub;
    const named = names.get(first.id);
    if (!named || heard(hub) > heard(named)) names.set(first.id, hub);
  }
  const holderOf = (reached: HostAccount): Holder | undefined => {
    const first = firstOf(reached);
    return first && { hubId: first.id, label: label(names.get(first.id) ?? first) };
  };
  const entries = <T>(from: readonly T[], id: (each: T) => string, reached: (each: T) => HostAccount) =>
    new Map(
      from.flatMap((each): [string, Holder][] => {
        const holder = holderOf(reached(each));
        return holder ? [[id(each), holder]] : [];
      }),
    );
  return {
    hubs: entries(hosts, (hub) => hub.id, (hub) => hub.account),
    servers: entries(
      servers,
      (server) => server.id,
      (server) => ({ user: server.username, host_key_fingerprints: [server.host_key_fingerprint] }),
    ),
    boxes: new Map(
      listings
        .filter((computer) => !computer.account)
        .map((computer) => [
          computer.hubId,
          entries(computer.boxes ?? [], (box) => box.box_id, (box) => box),
        ]),
    ),
  };
}

/** Equal for every pairing of a full Host's account. Keep the actual
 *  pairing ID for commands, even when another ID stands for the account. */
export function accountId(id: string, held?: HeldAccounts["hubs"]): string {
  return held?.get(id)?.hubId ?? id;
}

/** What each account said, once. A Host set up again has two pairings
 *  (above): the one that can be reached speaks for both, or the one read last. */
export function oneOfEachAccount<
  S extends { readonly id: string; readonly reachable: boolean; readonly readAtMs: number },
>(sources: readonly S[], held: HeldAccounts["hubs"]): readonly S[] {
  const spoken = new Map<string, S>();
  for (const source of sources) {
    const account = accountId(source.id, held);
    const other = spoken.get(account);
    const better =
      !other ||
      (source.reachable === other.reachable ? source.readAtMs > other.readAtMs : source.reachable);
    if (better) spoken.set(account, source);
  }
  return [...spoken.values()];
}

/** The key of a session on a Host's account. It can't be a session id, and
 *  names the hub, so no two machines' sessions ever share one. */
export function heldRowKey(holder: Holder, sessionId: string): string {
  return JSON.stringify(["held", holder.hubId, sessionId]);
}

/** The group a Host's rows sit in when no computer placed them: its own,
 *  apart from every computer's group whatever their names. */
export function hostGroupId(holder: Holder): string {
  return JSON.stringify(["host", holder.hubId]);
}
