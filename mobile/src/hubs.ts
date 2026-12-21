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
import type { HubProbe, HubRow } from "./ipc";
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
export function hubListing(hub: HubRow, probe: HubProbe & KeyAskWire & PersonalWire): HubSessions {
  return {
    hubId: hub.id,
    hubLabel: hubTitle(hub),
    reachable: true,
    sessions: probe.sessions,
    newerPhoneFeature: probe.newer_phone_feature,
    ...(probe.agent_spawn ? { agentSpawn: probe.agent_spawn } : {}),
    // Only where the computer takes an answer: an ask the phone can't answer
    // is the computer's own card.
    ...(probe.ssh_key_answer && probe.ssh_key_asks?.length
      ? { keyAsks: probe.ssh_key_asks }
      : {}),
    ...(probe.personal ? { personal: true as const } : {}),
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
  return [...hubs].sort((left, right) => {
    const byTitle = hubTitle(left).localeCompare(hubTitle(right), "ko");
    if (byTitle !== 0) return byTitle;
    return left.id.localeCompare(right.id, "ko");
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

/**
 * The pinned hub closed cleanly before writing any frame (`HubClientError::
 * Silent`, #3343). This is not a refusal — a reset or rolled-back computer
 * does the same — so the phone keeps its pairing and keeps trying.
 */
export const HUB_SILENT = "hub_silent";

/** Failures that say nothing of the computer itself: the read never reached it. */
const UNREACHED: ReadonlySet<string> = new Set([
  "hub_unreachable",
  "hub_computer_offline",
  "hub_connection_lost",
]);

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
   * Those whose last read ended with a clean close before any answer
   * (`HUB_SILENT`), listed before or not: the pairing stays and Home retries
   * on the usual schedule while saying the computer isn't answering this phone.
   */
  readonly silent: readonly { readonly hubId: string; readonly hubLabel: string }[];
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
): UnreadHubs {
  const sorted = sortHubs(hubs);
  const unread = sorted.filter((hub) => !(hub.id in answered));
  return {
    awaiting: unread
      .filter(
        (hub) =>
          !LOST.has(errors[hub.id]) &&
          errors[hub.id] !== PHONE_OUTDATED &&
          errors[hub.id] !== HUB_SILENT,
      )
      .map(hubTitle),
    lost: unread.some((hub) => LOST.has(errors[hub.id])),
    outdated: sorted
      .filter((hub) => errors[hub.id] === PHONE_OUTDATED)
      .map((hub) => ({ hubId: hub.id, hubLabel: hubTitle(hub) })),
    silent: sorted
      .filter((hub) => errors[hub.id] === HUB_SILENT)
      .map((hub) => ({ hubId: hub.id, hubLabel: hubTitle(hub) })),
  };
}

/**
 * 이 컴퓨터에 어디서 닿을 수 있는지, 한 줄로.
 *
 * 이 문장이 목록에 있는 이유: 릴레이가 없는 컴퓨터는 집을 나서는 순간 조용히
 * 안 붙는데, 그 실패는 앱이 고장난 것과 구별되지 않는다. 나가기 전에 읽을 수
 * 있는 자리는 목록뿐이다.
 *
 * `t()`를 여기서 부르지 않고 한국어 원문(=번역 키)을 돌려준다. 화면이 번역하고,
 * 이 함수는 로케일과 무관하게 같은 값을 돌려주는 순수 함수로 남는다 —
 * `sessionListView`의 `FILTER_LABEL`이 같은 규칙이다.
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
