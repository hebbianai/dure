import type { SshConfigHost, SshHostConfig } from "@/types";
import { hasOnlyKeys, isRecord, nonEmptyString } from "@/lib/payloadGuards";
import { canonicalSshNetworkHost } from "@/lib/ssh/sshNetworkHost";

/** 등록 전 초안 — 저장소가 id를 붙이기 전 상태. */
type SshHostDraft = Omit<SshHostConfig, "id" | "registrationGeneration">;
export type SshConfigHostDraft = SshHostDraft & {
  sshConfigAlias: string;
  followsSshConfig: true;
};

/** Where a Host's connections go, and as whom. */
export type SshHostAddress = Pick<SshHostConfig, "host" | "port" | "user">;
/** That, which machine was there, and how the alias reached it. */
export type SshHostPlace = SshHostAddress & Pick<SshHostConfig, "knownHostsName" | "routeDigest">;

/** An address as a person reads it: `ops@db.example:2200`. */
export function sshHostAddressText({ user, host, port }: SshHostAddress): string {
  return `${user}@${host}:${port}`;
}

export function sameSshHostPlace(left: SshHostPlace, right: SshHostPlace): boolean {
  return (
    sameSshHostAddress(left, right) &&
    left.knownHostsName === right.knownHostsName &&
    left.routeDigest === right.routeDigest
  );
}

/** OpenSSH prints a literal address in its standard form, whatever way the
 *  config writes it. */
const standardHost = (host: string) => canonicalSshNetworkHost(host) ?? host.toLowerCase();

export function sameSshHostAddress(left: SshHostAddress, right: SshHostAddress): boolean {
  return (
    standardHost(left.host) === standardHost(right.host) &&
    left.port === right.port &&
    left.user === right.user
  );
}

export function normalizeSshConfigAlias(alias: string | undefined): string | undefined {
  const normalized = alias?.trim();
  return normalized ? normalized : undefined;
}

/** What every SSH connection request carries about a Host's route: the alias
 *  whose address, account and ProxyJump or ProxyCommand the connection follows,
 *  as `ssh <alias>` does, when the Host was registered to follow one, the
 *  machine it led to then, and how it reached that machine. */
export function sshConfigRoute(
  host: Pick<
    SshHostConfig,
    "sshConfigAlias" | "followsSshConfig" | "knownHostsName" | "routeDigest"
  >,
): Pick<SshHostConfig, "sshConfigAlias" | "knownHostsName" | "routeDigest"> {
  const alias = normalizeSshConfigAlias(host.sshConfigAlias);
  if (!alias || !host.followsSshConfig) return {};
  const { knownHostsName, routeDigest } = host;
  return {
    sshConfigAlias: alias,
    ...(knownHostsName ? { knownHostsName } : {}),
    ...(routeDigest ? { routeDigest } : {}),
  };
}

/** What a connection learned about the route of a Host saved before Dure kept
 *  one: the Host by what it was saved with, and the route digest to save. The
 *  backend tells it only for a connection that reached the saved place at a
 *  key it pins for the Host there. */
export interface LearnedSshRoute {
  readonly sshConfigAlias: string;
  readonly host: string;
  readonly port: number;
  readonly user: string;
  readonly knownHostsName: string | null;
  readonly routeDigest: string;
}

const LEARNED_ROUTE_KEYS = [
  "sshConfigAlias",
  "host",
  "port",
  "user",
  "knownHostsName",
  "routeDigest",
] as const satisfies readonly (keyof LearnedSshRoute)[];

/** The backend's word about a learned route, or undefined for anything else. */
export function readLearnedSshRoute(value: unknown): LearnedSshRoute | undefined {
  if (!isRecord(value) || !hasOnlyKeys(value, LEARNED_ROUTE_KEYS)) return undefined;
  const { sshConfigAlias, host, port, user, knownHostsName, routeDigest } = value;
  if (
    !nonEmptyString(sshConfigAlias) ||
    !nonEmptyString(host) ||
    typeof port !== "number" ||
    !Number.isInteger(port) ||
    typeof user !== "string" ||
    (knownHostsName !== null && !nonEmptyString(knownHostsName)) ||
    !nonEmptyString(routeDigest)
  ) {
    return undefined;
  }
  return { sshConfigAlias, host, port, user, knownHostsName, routeDigest };
}

/** Whether `learned` is about `host`: it follows that alias, has no route
 *  yet, and was saved where the alias led, as its requests describe it. */
export function learnsSshRoute(host: SshHostConfig, learned: LearnedSshRoute): boolean {
  const route = sshConfigRoute(host);
  return (
    route.sshConfigAlias === learned.sshConfigAlias &&
    route.routeDigest === undefined &&
    (route.knownHostsName ?? null) === learned.knownHostsName &&
    host.host === learned.host &&
    host.port === learned.port &&
    host.user === learned.user
  );
}

/** `~/.ssh/config` 호스트 → 등록 호스트 초안. `User`가 없으면 로컬 사용자명을 쓴다. */
export function sshConfigHostDraft(
  host: SshConfigHost,
  defaultUser: string,
): SshConfigHostDraft {
  return {
    name: host.alias,
    sshConfigAlias: host.alias.trim(),
    followsSshConfig: true,
    host: host.hostName,
    port: host.port ?? 22,
    user: host.user ?? defaultUser,
    // IdentityFile이 있으면 그 키로, 없으면 ssh-agent + 기본 키(auto).
    auth: host.identityFile ? "key" : "auto",
    keyPath: host.identityFile,
  };
}

/** Finds one registered projection of an explicitly selected SSH config route.
 *  Manual rows never pass through this identity policy. A Host that follows
 *  the alias is that route. One that only records it counts while it is saved
 *  with the draft's address: otherwise the person, or the config since, took
 *  it elsewhere, and the alias is another Host. */
export function findRegisteredHost(
  hosts: readonly SshHostConfig[],
  draft: Omit<SshConfigHostDraft, "followsSshConfig">,
): SshHostConfig | undefined {
  const alias = draft.sshConfigAlias.toLowerCase();
  const imported = hosts.filter(
    (host) => normalizeSshConfigAlias(host.sshConfigAlias)?.toLowerCase() === alias,
  );
  const routed =
    imported.find((host) => host.followsSshConfig) ??
    imported.find((host) => sameSshHostAddress(host, draft));
  if (routed) return routed;
  // Explicit selection is the conservative migration boundary for an
  // untouched pre-provenance import. Ambiguous customized/manual rows remain
  // separate instead of being silently reclassified.
  return hosts.find(
    (host) =>
      normalizeSshConfigAlias(host.sshConfigAlias) === undefined &&
      host.name === draft.name &&
      host.host === draft.host &&
      host.port === draft.port &&
      host.user === draft.user &&
      host.auth === draft.auth &&
      host.keyPath === draft.keyPath,
  );
}

/** Stable identity for one OpenSSH config destination across app windows. */
export function sshConfigHostId(alias: string): string {
  const encoded = Array.from(new TextEncoder().encode(alias.trim().toLowerCase()), (byte) =>
    byte.toString(16).padStart(2, "0"),
  ).join("");
  return `host-ssh-config-${encoded}`;
}
