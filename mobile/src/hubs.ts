/**
 * 페어링한 컴퓨터(허브)의 순수 로직. Tauri/DOM 없이 테스트된다.
 *
 * # 왜 SSH 서버와 같은 목록이 아닌가
 *
 * 두 경로는 공존하고, 무엇을 할 수 있는지가 서로 다르다. 허브는
 * 앱이 켜져 있어야 닿고 대신 앱만 아는 것까지 나르며, SSH는 앱이 꺼져 있어도
 * 닿는다. 한 목록에 섞으면 줄마다 되는 일이 달라지는데 화면은 그것을 말하지
 * 않게 되고, 사용자는 눌러 보고 나서야 안다.
 */

import type { HubSessions } from "./allSessions";
import { turnClock } from "./computerClock";
import { quietNotice, quietSince } from "./hubQuiet";
import type { HubProbe, HubRow } from "./ipc";
import type { FolderQuestionWire } from "./folderQuestionWire";
import type { KeyAskWire } from "./keyAskWire";
import type { PersonalWire } from "./personalCommands";
import { t } from "./i18n";

/**
 * 목록에 그릴 컴퓨터 한 줄.
 *
 * `id`(인증서 지문)를 라벨의 폴백으로 쓰지 않는다 — 지문은 사람이 기계를
 * 알아보는 데 쓸 수 없는 값이고, 라벨이 빈 컴퓨터는 주소로 부르는 편이 낫다.
 */
export function hubTitle(hub: HubRow): string {
  const label = hub.box_label.trim();
  return label.length > 0 ? label : hub.endpoint;
}

/**
 * What a computer that has just answered lists, as Home keeps it: the one
 * shape every read of a paired computer leaves behind.
 */
export function hubListing(hub: HubRow, probe: HubProbe & KeyAskWire & FolderQuestionWire & PersonalWire): HubSessions {
  return {
    hubId: hub.id,
    hubLabel: hubTitle(hub),
    reachable: true,
    sessions: probe.sessions,
    // Only functions travel with the listing. A clock sample is never part
    // of the census comparison, including when a computer omits its clock.
    ...(probe.sessions.some(row => row.presentation?.workingSinceMs !== undefined || row.presentation?.compactingSinceMs !== undefined || row.presentation?.heavyTurnWait !== undefined)
      ? { turnClock: turnClock(probe.now_unix_ms) } : {}),
    newerPhoneFeature: probe.newer_phone_feature,
    ...(probe.agent_spawn ? { agentSpawn: probe.agent_spawn } : {}),
    // Only where the computer takes an answer: an ask the phone can't answer
    // is the computer's own card.
    ...(probe.ssh_key_answer && probe.ssh_key_asks?.length
      ? { keyAsks: probe.ssh_key_asks }
      : {}),
    ...(probe.folder_answer && probe.folder_questions?.length
      ? { folderQuestions: probe.folder_questions }
      : {}),
    ...(probe.personal ? { personal: true as const } : {}),
    ...(probe.secret_v1 && probe.secret_until_v1 ? { secretUntilV1: true as const } : {}),
    ...(probe.secret_v1 ? { secretV1: true as const } : {}),
    ...(probe.personal && probe.personal_search_v1 ? { personalSearchV1: true as const } : {}),
    ...(probe.personal_answers ? { personalAnswers: true as const } : {}),
    ...(probe.messages_replace_v1 ? { messagesReplaceV1: true as const } : {}),
    ...(hub.account ? { account: hub.account } : {}),
    ...(probe.boxes?.length ? { boxes: probe.boxes } : {}),
  };
}

/**
 * How the list of paired computers names `hub`: a full Host's own hub by the
 * account the phone reaches there and the Host (#2247), as its confirm screen
 * named it.
 */
export function hubListLabel(hub: HubRow): string {
  return hub.account
    ? t("pairing.confirm.account", { user: hub.account.user, host: hubTitle(hub) })
    : hubTitle(hub);
}

/** What the dialog that forgets `hub` asks, as translation ids and their
 *  values: a full Host's own hub keeps this phone on its own list until a
 *  computer removes it there. */
export function forgetQuestion(hub: HubRow | undefined): {
  title: string;
  description: string;
  values: Record<string, string>;
} {
  if (hub?.account) {
    return {
      title: "computers.forgetHost.title",
      description: "computers.forgetHost.description",
      values: { server: hubListLabel(hub) },
    };
  }
  return {
    title: "이 컴퓨터를 잊을까요?",
    description:
      "{computer}의 세션이 이 폰의 목록에서 사라집니다. 이 컴퓨터가 넣어 준 SSH 호스트와 노트북의 기기 목록은 그대로입니다.",
    values: { computer: hub ? hubTitle(hub) : "" },
  };
}

/**
 * 정렬: 이름, 그다음 id.
 *
 * 이름이 같은 컴퓨터 둘(공장 기본 호스트명은 흔하다)이 화면을 새로 그릴 때마다
 * 자리를 바꾸지 않도록 id까지 내려가서 결정한다.
 */
export function sortHubs(hubs: readonly HubRow[]): HubRow[] {
  // Native alerts and server names have to pick this same first computer.
  // Compare UTF-16 units after folding case, then the original spelling.
  const compare = (a: string, b: string) => a < b ? -1 : a > b ? 1 : 0;
  return [...hubs].sort((left, right) => {
    const a = hubTitle(left);
    const b = hubTitle(right);
    return compare(a.toLowerCase(), b.toLowerCase()) || compare(a, b) || left.id.localeCompare(right.id, "ko");
  });
}

/** Failures that asking again never ends: the person has to pair again. */
const LOST: ReadonlySet<string> = new Set([
  "hub_not_this_machine",
  "hub_relay_required",
  "hub_unusable_pin",
]);

/**
 * The failure only an update of this phone ends: the computer lists its
 * sessions in a newer format than this version reads (`HubClientError::
 * PhoneOutdated`). Asking again changes nothing, and neither does pairing again.
 */
export const PHONE_OUTDATED = "hub_phone_outdated";

/** Failures that say nothing of the computer itself: the read never reached it. */
const UNREACHED: ReadonlySet<string> = new Set(["hub_unreachable", "hub_computer_offline"]);

/**
 * A computer's last failure, by code, after a read that failed with `failure`
 * (empty: it listed). A list this version can't read is the computer's own
 * answer, and a read that never reached it says nothing new about that. So it
 * stands until the computer lists or answers otherwise: Home keeps saying to
 * update rather than turn to wait for it each time the network drops.
 */
export function lastHubFailure(previous: string | undefined, failure: string): string {
  return previous === PHONE_OUTDATED && UNREACHED.has(failure) ? PHONE_OUTDATED : failure;
}

/** What Home knows about the paired computers whose sessions it can't list. */
export interface UnreadHubs {
  /** Those not listed since the app started that can still answer; the app keeps asking them. */
  readonly awaiting: readonly string[];
  /** Whether one not listed since the app started never will until it is paired again. */
  readonly lost: boolean;
  /**
   * Those whose last answer was a list this version can't read, listed before
   * or not (`phoneUpdate.ts`).
   */
  readonly outdated: readonly { readonly hubId: string; readonly hubLabel: string }[];
  /**
   * Set only when every computer in `awaiting` has gone quiet (#2537):
   * their titles and the earliest `offline_since_unix_ms` among them.
   */
  readonly quiet?: { readonly computers: readonly string[]; readonly sinceMs: number };
}

/**
 * The paired computers whose sessions Home can't list. Nothing is known about
 * what runs on one that has not listed them since the app started, so a list
 * without its rows is unread, not empty. `errors` holds each computer's last
 * failure, by code.
 */
export function unreadHubs(
  hubs: readonly HubRow[],
  answered: Readonly<Record<string, unknown>>,
  errors: Readonly<Record<string, string>>,
  nowMs: number = Date.now(),
): UnreadHubs {
  const sorted = sortHubs(hubs);
  const unread = sorted.filter((hub) => !(hub.id in answered));
  const awaitingHubs = unread.filter((hub) => !LOST.has(errors[hub.id]) && errors[hub.id] !== PHONE_OUTDATED);
  const quietTimes = awaitingHubs.map((hub) => quietSince(hub, errors[hub.id], nowMs));
  const quiet =
    awaitingHubs.length > 0 && quietTimes.every((since): since is number => since !== undefined)
      ? { computers: awaitingHubs.map(hubTitle), sinceMs: Math.min(...quietTimes) }
      : undefined;
  return {
    awaiting: awaitingHubs.map(hubTitle),
    lost: unread.some((hub) => LOST.has(errors[hub.id])),
    outdated: sorted
      .filter((hub) => errors[hub.id] === PHONE_OUTDATED)
      .map((hub) => ({ hubId: hub.id, hubLabel: hubTitle(hub) })),
    ...(quiet ? { quiet } : {}),
  };
}

/** Rows for Settings › Computers, replacing the reach line for any quiet hub (#2537). */
export function computerListItems(
  hubs: readonly HubRow[],
  hubErrors: Readonly<Record<string, string>>,
  nowMs: number = Date.now(),
): {
  readonly id: string;
  readonly label: string;
  readonly endpoint?: string;
  readonly reach: string;
  readonly quiet?: string;
}[] {
  return sortHubs(hubs).map((hub) => {
    const since = quietSince(hub, hubErrors[hub.id], nowMs);
    return {
      id: hub.id,
      label: hubListLabel(hub),
      endpoint: shownEndpoint(hub),
      reach: hubReach(hub),
      ...(since === undefined ? {} : { quiet: quietNotice(since, nowMs) }),
    };
  });
}

/**
 * Where this computer can be reached from, in one line.
 *
 * The list says it because a computer with no relay quietly stops connecting
 * the moment the person leaves home, and that failure looks like a broken
 * app. The list is the one place to read it before going out.
 *
 * It returns the copy key, not `t()`'s words: the screen translates, and this
 * stays a pure function that gives the same value in every locale.
 */
export function hubReach(hub: HubRow): string {
  return reachOf(hub.relay_offered);
}

/**
 * The same sentence for an offer that is not a saved row yet.
 *
 * The confirm screen runs before anything is stored, so it has no `HubRow` to
 * ask. Kept beside `hubReach` rather than copied: two copies of a sentence
 * drift, and a phone that says "reachable from anywhere" in one screen and
 * "pair again" in the next is describing two different computers.
 */
export function reachOf(relayOffered: boolean): string {
  return relayOffered
    ? "밖에서도 연결됩니다"
    : "인터넷 릴레이가 없습니다 · 다시 페어링하세요";
}

/**
 * The address a computer's line shows, if any.
 *
 * A phone reaches a computer that has a relay only through the relay, never
 * at this address, and a computer whose Dure backend hosts the hub names port
 * 0 here (#1246). So a relay computer's line says only that it is reachable.
 * A computer without a relay keeps its address: beside "pair again" it is how
 * the person tells which computer that is.
 */
export function shownEndpoint(
  hub: Pick<HubRow, "endpoint" | "relay_offered">,
): string | undefined {
  return hub.relay_offered ? undefined : hub.endpoint;
}

/** The line under a computer's name: its address when it shows one, then its reach. */
export function placeLine(endpoint: string | undefined, reach: string): string {
  return endpoint === undefined ? reach : `${endpoint} · ${reach}`;
}
