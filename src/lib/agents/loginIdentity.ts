/** The latest local identity per login in this window, shared by every surface. */
import { useLayoutEffect, useMemo } from "react";
import { create } from "zustand";
import { useShallow } from "zustand/react/shallow";
import { accountLoginIdentity, type AccountLoginIdentity } from "@/lib/ipc";
import type { Provider } from "@/types";

const TTL_MS = 20_000;
type Login = {
  value?: AccountLoginIdentity | null;
  at?: number;
  pending?: Promise<AccountLoginIdentity>;
  signedInAtMs?: number;
};
const useLogins = create<Readonly<Record<string, Login>>>()(() => ({}));

export function loginIdentityKey(provider: Provider, dir: string | undefined): string {
  return `${provider}|${dir ?? ""}`;
}

type LocalLogin = { provider: Provider; dir: string | undefined; key: string };
const visible = new Map<string, { login: LocalLogin; readers: number }>();

function read({ provider, dir, key }: LocalLogin, keepShown = false): void {
  const last = useLogins.getState()[key];
  if (last?.pending) return;
  // A sign-out can change outside this window. A view that opens doesn't show
  // it until confirmed again; one that shows it already keeps it until then,
  // so the click that brings the window forward still finds its Sign in.
  const previous = last?.value?.status === "unauthenticated" ? undefined : last?.value;
  if (previous && last.at !== undefined && Date.now() - last.at < TTL_MS) return;

  const pending = accountLoginIdentity(provider, dir);
  useLogins.setState({ [key]: { ...last, value: keepShown ? last?.value : previous, pending } });
  const finish = (value: AccountLoginIdentity | null, at: number | undefined) => {
    const current = useLogins.getState()[key];
    // Invalidation retires the pending read even if it finishes last.
    if (current?.pending !== pending) return;
    useLogins.setState({ [key]: { ...current, value, at, pending: undefined } });
  };
  void pending.then(
    (value) => finish(value, Date.now()),
    () => finish(previous ?? null, last?.at),
  );
}

function recheckSignedOut(): void {
  for (const { login } of visible.values()) {
    if (useLogins.getState()[login.key]?.value?.status === "unauthenticated") read(login, true);
  }
}

function watch(login: LocalLogin): () => void {
  if (!visible.size) window.addEventListener("focus", recheckSignedOut);
  const entry = visible.get(login.key) ?? { login, readers: 0 };
  entry.readers++;
  visible.set(login.key, entry);
  read(login);
  return () => {
    if (--entry.readers === 0) visible.delete(login.key);
    if (!visible.size) window.removeEventListener("focus", recheckSignedOut);
  };
}

/** Reads a login anew where it is shown: it may have changed outside Dure. */
export function rereadLoginIdentity(provider: Provider, dir: string | undefined): void {
  const key = loginIdentityKey(provider, dir);
  useLogins.setState((logins) => ({ [key]: { signedInAtMs: logins[key]?.signedInAtMs } }));
  const entry = visible.get(key);
  if (entry) read(entry.login);
}

/** A login of this computer by its folder, or one a server keeps, by its
 * reference there. */
type SignedInLogin = { provider: Provider; dir?: string; server?: { id: string; referenceId?: string } };

const loginKey = ({ provider, dir, server }: SignedInLogin) =>
  server ? `${provider}|${JSON.stringify([server.id, server.referenceId])}` : loginIdentityKey(provider, dir);

export function noteLoginSignedIn(login: SignedInLogin): void {
  const key = loginKey(login);
  useLogins.setState((logins) => ({ [key]: { ...logins[key], signedInAtMs: Date.now() } }));
}

/** When a sign-in to the login last worked in this window. */
export const useLoginSignedInAt = (login: SignedInLogin | undefined): number | undefined =>
  useLogins((logins) => login && logins[loginKey(login)]?.signedInAtMs);

/** Drops any cached identity for a login that just finished signing in so the
 * next menu or settings view, or one that is open, reads the fresh identity. */
export function clearLoginIdentityCache(
  provider: Provider,
  dir: string | undefined,
): void {
  rereadLoginIdentity(provider, dir);
  noteLoginSignedIn({ provider, dir });
}

/** Undefined while the first read is pending, null on failure or without
 * a provider. An omitted directory means the provider's default login. */
export function useLoginIdentity(
  provider: Provider | undefined,
  dir: string | undefined,
): AccountLoginIdentity | null | undefined {
  const key = provider && loginIdentityKey(provider, dir);
  useLayoutEffect(() => {
    if (provider && key) return watch({ provider, dir, key });
  }, [provider, dir, key]);
  return useLogins((logins) => key ? logins[key]?.value : null);
}

/** A closed menu still follows shared results, but requests no reads. */
export function useLoginIdentities(
  provider: Provider,
  dirs: readonly (string | undefined)[],
  enabled: boolean,
): {
  identities: ReadonlyMap<string, AccountLoginIdentity | null | undefined>;
  signedInAt: ReadonlyMap<string, number>;
} {
  const dirStamp = JSON.stringify(dirs);
  const entries = useMemo(() => {
    const unique = new Map<string, LocalLogin>();
    for (const dir of dirs) {
      const key = loginIdentityKey(provider, dir);
      unique.set(key, { provider, dir, key });
    }
    return [...unique.values()];
  }, [provider, dirStamp]);
  const logins = useLogins(useShallow((all) => entries.map(({ key }) => all[key])));
  useLayoutEffect(() => {
    if (!enabled) return;
    const stops = entries.map(watch);
    return () => {
      for (const stop of stops) stop();
    };
  }, [entries, enabled]);

  return useMemo(() => {
    const identities = new Map<string, AccountLoginIdentity | null | undefined>();
    const signedInAt = new Map<string, number>();
    entries.forEach(({ key }, index) => {
      const login = logins[index];
      identities.set(key, login?.value);
      if (login?.signedInAtMs !== undefined) signedInAt.set(key, login.signedInAtMs);
    });
    return { identities, signedInAt };
  }, [entries, logins]);
}
