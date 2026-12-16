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
 *
 * Such a row is keyed by the Host's hub and its session (`heldRowKey`), so no
 * other source's row, nor another hub's word about it, is ever taken for it.
 */

/** Rust `HostMachine`: the account a full Host's own hub runs as, as its
 *  code named it. */
export interface HostAccount {
  readonly user: string;
  readonly host_key_fingerprints: readonly string[];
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

/** The Host's hub whose account a row is on: its id and its name. */
export interface Holder {
  readonly hubId: string;
  readonly label: string;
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
 * The Host's hub that holds each of this phone's SSH servers, by server id:
 * the first by id whose account the server reaches. A server no Host's hub
 * holds is left out.
 */
export function heldServers<H extends Hub>(
  hubs: readonly H[],
  servers: readonly Server[],
  label: (hub: H) => string,
): ReadonlyMap<string, Holder> {
  const hosts = hubs
    .filter((hub): hub is H & { account: HostAccount } => Boolean(hub.account))
    .sort((left, right) => left.id.localeCompare(right.id));
  const held = new Map<string, Holder>();
  for (const server of servers) {
    const host = hosts.find((hub) =>
      sameAccount(hub.account, server.username, server.host_key_fingerprint),
    );
    if (host) held.set(server.id, { hubId: host.id, label: label(host) });
  }
  return held;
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
