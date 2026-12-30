/**
 * 로그인 credential 정체성(이메일·플랜) 조회 훅 — 팝오버가 열릴 때만 마운트되는
 * 위치에서 쓰고, 같은 대상은 60초 캐시로 IPC 왕복을 아낀다. 계정 전환/재로그인
 * 반영은 캐시 만료로 충분하다(표시용 정보).
 */
import { useEffect, useMemo, useState } from "react";
import { create } from "zustand";
import { accountLoginIdentity, type AccountLoginIdentity } from "@/lib/ipc";
import type { Provider } from "@/types";

// 짧게 둔다: 같은 dir에 재로그인하면(계정 전환이 아니라 로그인 교체) 키가
// 그대로라 캐시가 이전 이메일을 보여줄 수 있다 — 표시용이므로 TTL로 자가
// 치유하되 그 창을 20초로 제한한다.
const TTL_MS = 20_000;
const cache = new Map<string, { at: number; value: AccountLoginIdentity }>();
/** Per login of this window: which read of it is due, so what shows it reads it
 * again, and when a sign-in to it last worked here. */
const useLogins = create<Readonly<Record<string, { due: number; signedInAtMs?: number }>>>()(() => ({}));

export function loginIdentityKey(provider: Provider, dir: string | undefined): string {
  return `${provider}|${dir ?? ""}`;
}

function freshCachedIdentity(key: string): AccountLoginIdentity | undefined {
  const hit = cache.get(key);
  return hit && Date.now() - hit.at < TTL_MS ? hit.value : undefined;
}

/** Reads a login anew where it is shown: it may have changed outside Dure. */
export function rereadLoginIdentity(provider: Provider, dir: string | undefined): void {
  const key = loginIdentityKey(provider, dir);
  cache.delete(key);
  useLogins.setState((logins) => ({ [key]: { ...logins[key], due: (logins[key]?.due ?? 0) + 1 } }));
}

/** A login of this computer by its folder, or one a server keeps, by its
 * reference there. */
type SignedInLogin = { provider: Provider; dir?: string; server?: { id: string; referenceId?: string } };

const loginKey = ({ provider, dir, server }: SignedInLogin) =>
  server ? `${provider}|${JSON.stringify([server.id, server.referenceId])}` : loginIdentityKey(provider, dir);

export function noteLoginSignedIn(login: SignedInLogin): void {
  const key = loginKey(login);
  useLogins.setState((logins) => ({ [key]: { due: logins[key]?.due ?? 0, signedInAtMs: Date.now() } }));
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
  const shown = provider && loginIdentityKey(provider, dir);
  const due = useLogins((logins) => (shown ? (logins[shown]?.due ?? 0) : 0));
  const [read, setRead] = useState<{ key: string; due: number; value: AccountLoginIdentity | null }>();
  useEffect(() => {
    if (!provider || !shown) return;
    const hit = freshCachedIdentity(shown);
    if (hit) {
      setRead({ key: shown, due, value: hit });
      return;
    }
    let stale = false;
    const startedDue = due;
    accountLoginIdentity(provider, dir)
      .then((value) => {
        if (stale || (useLogins.getState()[shown]?.due ?? 0) !== startedDue) return;
        cache.set(shown, { at: Date.now(), value });
        setRead({ key: shown, due: startedDue, value });
      })
      .catch(() => {
        // Keep a prior read from the same epoch; never preserve a pre-invalidation read.
        if (stale || (useLogins.getState()[shown]?.due ?? 0) !== startedDue) return;
        setRead((last) =>
          last?.key === shown && last.due === startedDue
            ? last
            : { key: shown, due: startedDue, value: null },
        );
      });
    return () => {
      stale = true;
    };
  }, [provider, dir, shown, due]);
  // One being read again stays as it was until then.
  if (!shown) return null;
  return read?.key === shown ? read.value : undefined;
}

/** Reads login identities for local directories when `enabled` is true, reusing
 * the shared TTL cache and sign-in timestamps without issuing calls while closed. */
export function useLoginIdentities(
  provider: Provider,
  dirs: readonly (string | undefined)[],
  enabled: boolean,
): {
  identities: ReadonlyMap<string, AccountLoginIdentity | null | undefined>;
  signedInAt: ReadonlyMap<string, number>;
} {
  const dirStamp = dirs.map((dir) => dir ?? "\0").join("\u0001");
  const entries = useMemo(() => {
    const seen = new Set<string>();
    return dirs.flatMap((dir) => {
      const key = loginIdentityKey(provider, dir);
      if (seen.has(key)) return [];
      seen.add(key);
      return [{ key, dir }];
    });
  }, [provider, dirStamp]);
  const loginsStamp = useLogins((logins) =>
    entries.map(({ key }) => `${logins[key]?.due ?? 0}:${logins[key]?.signedInAtMs ?? ""}`).join(","),
  );
  const [reads, setReads] = useState<
    Readonly<Record<string, { due: number; value: AccountLoginIdentity | null }>>
  >({});

  useEffect(() => {
    void loginsStamp;
    if (!enabled) return;
    let stale = false;
    for (const { key, dir } of entries) {
      const startedDue = useLogins.getState()[key]?.due ?? 0;
      const hit = freshCachedIdentity(key);
      if (hit) {
        setReads((prev) =>
          prev[key]?.due === startedDue && prev[key]?.value === hit
            ? prev
            : { ...prev, [key]: { due: startedDue, value: hit } },
        );
        continue;
      }
      accountLoginIdentity(provider, dir)
        .then((value) => {
          if (stale || (useLogins.getState()[key]?.due ?? 0) !== startedDue) return;
          cache.set(key, { at: Date.now(), value });
          setReads((prev) => ({ ...prev, [key]: { due: startedDue, value } }));
        })
        .catch(() => {
          if (stale || (useLogins.getState()[key]?.due ?? 0) !== startedDue) return;
          setReads((prev) =>
            prev[key]?.due === startedDue
              ? prev
              : { ...prev, [key]: { due: startedDue, value: null } },
          );
        });
    }
    return () => {
      stale = true;
    };
  }, [provider, entries, loginsStamp, enabled]);

  return useMemo(() => {
    const identities = new Map<string, AccountLoginIdentity | null | undefined>();
    const signedInAt = new Map<string, number>();
    const logins = useLogins.getState();
    for (const { key } of entries) {
      const currentDue = logins[key]?.due ?? 0;
      const retained = reads[key];
      const retainedValue =
        retained && retained.due === currentDue ? retained.value : undefined;
      identities.set(key, freshCachedIdentity(key) ?? retainedValue);
      const at = logins[key]?.signedInAtMs;
      if (at !== undefined) signedInAt.set(key, at);
    }
    return { identities, signedInAt };
  }, [entries, reads, loginsStamp]);
}
