/**
 * 로그인 credential 정체성(이메일·플랜) 조회 훅 — 팝오버가 열릴 때만 마운트되는
 * 위치에서 쓰고, 같은 대상은 60초 캐시로 IPC 왕복을 아낀다. 계정 전환/재로그인
 * 반영은 캐시 만료로 충분하다(표시용 정보).
 */
import { useEffect, useState } from "react";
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

function cacheKey(provider: Provider, dir: string | undefined): string {
  return `${provider}|${dir ?? ""}`;
}

/** Reads a login anew where it is shown: it may have changed outside Dure. */
export function rereadLoginIdentity(provider: Provider, dir: string | undefined): void {
  const key = cacheKey(provider, dir);
  cache.delete(key);
  useLogins.setState((logins) => ({ [key]: { ...logins[key], due: (logins[key]?.due ?? 0) + 1 } }));
}

/** A login of this computer by its folder, or one a server keeps, by its
 * reference there. */
type SignedInLogin = { provider: Provider; dir?: string; server?: { id: string; referenceId?: string } };

const loginKey = ({ provider, dir, server }: SignedInLogin) =>
  server ? `${provider}|${JSON.stringify([server.id, server.referenceId])}` : cacheKey(provider, dir);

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
  const shown = provider && cacheKey(provider, dir);
  const due = useLogins((logins) => (shown ? logins[shown]?.due : undefined));
  const [read, setRead] = useState<{ key: string; value: AccountLoginIdentity | null }>();
  useEffect(() => {
    void due;
    if (!provider) return;
    const key = cacheKey(provider, dir);
    const hit = cache.get(key);
    if (hit && Date.now() - hit.at < TTL_MS) {
      setRead({ key, value: hit.value });
      return;
    }
    let stale = false;
    accountLoginIdentity(provider, dir)
      .then((value) => {
        cache.set(key, { at: Date.now(), value });
        if (!stale) setRead({ key, value });
      })
      .catch(() => {
        // A failed refresh keeps the previous identity for this login.
        if (!stale) setRead((last) => last?.key === key ? last : { key, value: null });
      });
    return () => {
      stale = true;
    };
  }, [provider, dir, due]);
  // One being read again stays as it was until then.
  if (!shown) return null;
  return read?.key === shown ? read.value : undefined;
}
