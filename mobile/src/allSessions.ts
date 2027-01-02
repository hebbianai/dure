/**
 * 두 경로에서 온 세션을 **한 목록**으로. Tauri/DOM 없이 시험된다.
 *
 * 폰은 같은 세션에 두 길로 닿는다. SSH 로 서버에 직접 붙는 길과, 노트북의 허브를
 * 거치는 길이다. 지금까지
 * 두 길은 두 화면이었고, 그래서 사용자는 자기 세션을 찾으려면 어느 길로 오는
 * 것인지를 먼저 알아야 했다 — 그건 앱의 사정이지 사용자의 관심사가 아니다.
 *
 * 이 파일은 그 둘을 사용자가 노트북에서 만든 데스크탑 아래에 함께 세운다.
 *
 * # 무엇이 어느 목록에 있는가
 *
 * - **허브 카탈로그**는 노트북 로컬 세션과 노트북이 닿는 원격 세션을 함께 나른다.
 *   노트북이 꺼지면 통째로 사라진다.
 * - **SSH 인구조사**는 등록한 서버들의 세션이다. 노트북과 무관하게 살아 있다.
 *
 * 그래서 노트북을 끄면 데스크탑 묶음은 서 있는데 그 안의 로컬 줄만 없어진다.
 * 그것이 사용자가 설계한 모양이다 — 서버 줄은 열리고 노트북 줄은 못 연다.
 *
 * # 없어진 줄을 지어내지 않는다
 *
 * 기억하고 있는 것은 **자리**뿐이다(`layout_store`). 제목·제공자·상태는 기억하지
 * 않는다. 그래서 지금 어느 목록에도 없는 세션은 줄로 그리지 않되, 사용자가
 * 만든 데스크탑 묶음은 남겨 둔다.
 *
 * 제목을 캐시하지 않는 것은 자리 문제가 아니라 판단이다. 제목은 대화 내용에서
 * 나온다(`conv.rs`). 그것을 폰의 평문 파일에 남기는 것은 별도의 결정이고, 이
 * 화면을 위해 슬쩍 넘어갈 일이 아니다.
 */

import type { TurnClock } from "./computerClock";
import type { CensusRow } from "./census";
import { opensChatOnly, restingAgentId } from "./chat";
import { queueKey } from "./chatQueue";
import { type HeldAccounts, type HostAccount, type Holder, heldRowKey, type ListedBoxes } from "./hostAccounts";
import type { Arrangements } from "./hostArrangement";
import { hostListing, type HostListing } from "./hostListing";
import { agentPlace, writablePlace } from "./personalPlaces";
import type { HubLayout, HubPlacement, HubProbeSession } from "./ipc";
import type { HubFolderQuestion } from "./folderQuestionWire";
import type { HubKeyAsk } from "./keyAskWire";
import type { AgentKind, RunState } from "./sessionRows";
import { agentKind, lifecycleState } from "./sessionRows";
import type { RemoteSession } from "./sessions";

/** The phone's projection of a session can name a granting computer
 * different from the one relaying the session. */
type ListedHubSession = HubProbeSession & { readonly boxLabelHubId?: string };

/** 이 줄이 어느 길로 왔는지, 그리고 여는 데 필요한 것. `holder` is the full
 *  Host's own hub whose account the row is on (`hostAccounts.ts`): the hub
 *  itself, the one that holds the server an SSH row came from, or the one
 *  that lists a computer's session too (`hostListing.ts`). */
export type UnifiedSource =
  | {
      kind: "ssh";
      serverId: string;
      serverLabel: string;
      reachable: boolean;
      session: RemoteSession;
      holder?: Holder;
    }
  | {
      kind: "hub";
      hubId: string;
      hubLabel: string;
      reachable: boolean;
      personal?: true;
      session: ListedHubSession;
      holder?: Holder;
      /** The Host whose account the hub reached the session as, also while
       *  that Host's hub does not list it: what this phone keeps of the agent
       *  is kept under it ([`agentKey`]). */
      account?: Holder;
    };

/**
 * The key a row is kept under: its session id, or for a row on a full
 * Host's account, that Host's hub and the session (`heldRowKey`), so that no
 * other source's row, nor another hub's word about one, is taken for it.
 */
function rowKey(sessionId: string, holder?: Holder): string {
  return holder ? heldRowKey(holder, sessionId) : sessionId;
}

/** The key a hub's session is listed under, as [`rowKey`] keys its row. */
export function hubSessionKey(
  hosts: HostListing,
  hub: HubSessions,
  session: HubProbeSession,
): string {
  return rowKey(session.session_id, hosts.holder(hub, session));
}

/** Keep the matching session with its route. A computer may list two boxes
 * with the same session ID. Only an unambiguous ID can address a request
 * that carries neither the box nor the agent. */
export interface RowRoute {
  readonly hub: HubSessions;
  readonly session: HubProbeSession;
  readonly unique: boolean;
}

export function routesForRow(input: ListingInput, key: string, source?: SessionSource): RowRoute[] {
  const hosts = hostListing(input);
  const routes: RowRoute[] = [];
  for (const hub of input.hubs) {
    const matches = hub.sessions.filter((session) => hubSessionKey(hosts, hub, session) === key);
    if (!matches.length) continue;
    const id = matches[0].session_id;
    // Until the Hosts answer, two boxes can still share the bare key.
    // Only the displayed box can supply an agent in that case.
    const unresolved = matches.length > 1 && key === id;
    const unique = !unresolved && !hub.sessions.some((other) =>
      other.session_id === id && hubSessionKey(hosts, hub, other) !== key);
    for (const session of matches) {
      if (unresolved && !(source?.kind === "hub" && source.id === hub.hubId && source.boxId === session.box_id)) continue;
      routes.push({ hub, session, unique });
    }
  }
  return routes;
}

/**
 * What this phone keeps of a hub's agent is kept under: its conversation, or
 * for an agent on a full Host's account, that account and the agent, so that
 * it holds whichever way the agent's row came.
 */
export function agentKey(source: Extract<UnifiedSource, { kind: "hub" }>): string {
  const { box_id, workspace_id, session_id } = source.session;
  return source.account
    ? heldRowKey(source.account, session_id)
    : queueKey(source.hubId, box_id, workspace_id, session_id);
}

/** [`agentKey`] of the session `sessionId` of the hub `hubId`, when that is on
 *  a full Host's account: any of that Host's own hub, also before it answered,
 *  and of a computer one it listed. */
export function heldAgentKey(
  input: ListingInput,
  hubId: string,
  sessionId: string,
): string | undefined {
  const own = input.held?.hubs.get(hubId);
  if (own) return heldRowKey(own, sessionId);
  const hub = input.hubs.find((each) => each.hubId === hubId);
  const session = hub?.sessions.find((each) => each.session_id === sessionId);
  const account = hub && session && hostListing(input).account(hub, session);
  return account && heldRowKey(account, sessionId);
}

/**
 * Can the row be attached to: the machine answers *and* the session is up.
 *
 * Both arms of `UnifiedSource` carry `reachable`, so neither this nor any
 * caller has to ask which transport a row came by. That question used to be
 * asked inline as `kind !== "hub" || reachable`, which quietly meant every SSH
 * row was reachable — the whole reason a dead server's projects fell out of the
 * list instead of going dim.
 */
export function sourceOpenable(source: UnifiedSource): boolean {
  return source.reachable && source.session.ready;
}

/** A route into Work can open a chat even when no terminal remains. */
export function opensFromWork(source: UnifiedSource): boolean {
  return source.reachable && (source.session.ready || opensChatOnly(source.session) ||
    (source.kind === "hub" && !!restingAgentId(source.session, source.personal)));
}

/** Keep both the route to the transcript and the account for messages. */
export function hubSessionOrigin(source: Extract<UnifiedSource, { kind: "hub" }>) {
  return {
    kind: "hub" as const,
    id: source.hubId,
    label: source.session.box_label.trim() || source.hubLabel,
    boxId: source.session.box_id,
    place: agentPlace(source),
    holder: source.holder,
  };
}

/** Where a listed session is opened: over the phone's own SSH, or a Hub. */
export type SessionSource =
  | { kind: "ssh"; id: string; label: string; holder?: Holder }
  | ReturnType<typeof hubSessionOrigin>;

export function sessionOrigin(source: UnifiedSource): SessionSource {
  return source.kind === "ssh"
    ? { kind: "ssh", id: source.serverId, label: source.serverLabel, holder: source.holder }
    : hubSessionOrigin(source);
}

/** A Host answering after the terminal opened can change its Work key.
 * Resolve the same endpoint again, keeping the original key if it disappeared. */
export function currentRowKey(input: ListingInput, source: SessionSource, sessionId: string): string {
  if (source.kind === "ssh") return rowKey(sessionId, input.held?.servers.get(source.id) ?? source.holder);
  const hub = input.hubs.find((item) => item.hubId === source.id);
  const session = hub?.sessions.find((item) => item.box_id === source.boxId && item.session_id === sessionId);
  return hub && session ? hubSessionKey(hostListing(input), hub, session) : rowKey(sessionId, source.holder);
}

/** 합친 목록의 한 줄. */
export interface UnifiedRow {
  /** What the row is kept under ([`rowKey`]): two sources with one key are
   *  one row. */
  key: string;
  /** hmux 세션 id. 두 목록이 같은 세션을 가리킬 때 쓰는 값이다. */
  sessionId: string;
  title: string;
  state: RunState;
  agent: AgentKind;
  /** 뱃지에 적을 이름 — 실행 프로그램이 제공자를 이긴다. */
  label: string;
  /** 사이드바에서 이 세션이 속한 프로젝트. */
  project: string;
  /** 그 세션이 올라앉은 git 브랜치. 노트북이 모르면 없다. */
  branch?: string;
  /** 사이드바에서의 자리. 정렬에만 쓴다. */
  order: number;
  source: UnifiedSource;
  /** The Host whose group the row sits in: a row on a Host's account that no
   *  computer's sidebar places. */
  hostGroup?: Holder;
}

/** 한 데스크탑. */
interface UnifiedGroup {
  readonly label: string;
  readonly rows: UnifiedRow[];
}

export interface UnifiedListing {
  readonly groups: UnifiedGroup[];
}

/** Merge the computers' sidebars in hub ID order. Resolve each placement
 * before merging: the same session ID can name a different row on another
 * computer. A single placement for two distinct rows cannot name either. */
export function mergeLayouts(layouts: Record<string, HubLayout>, input: ListingInput): HubLayout {
  const hosts = hostListing(input);
  // A second distinct key makes the placement ambiguous.
  type Owners = Map<string, string | null>;
  function record(owners: Owners, id: string, key: string) {
    const before = owners.get(id);
    owners.set(id, before === undefined || before === key ? key : null);
  }
  const listed: Owners = new Map();
  for (const { serverId, session } of input.census) {
    record(listed, session.session_id, rowKey(session.session_id, input.held?.servers.get(serverId)));
  }
  const byHub = new Map<string, Owners>();
  for (const hub of input.hubs) {
    const owners: Owners = new Map();
    byHub.set(hub.hubId, owners);
    for (const session of hub.sessions) {
      const key = hubSessionKey(hosts, hub, session);
      record(owners, session.session_id, key);
      record(listed, session.session_id, key);
    }
  }
  const placements: Record<string, HubPlacement> = {};
  const desktopOrder: string[] = [];
  for (const hubId of Object.keys(layouts).sort()) {
    const layout = layouts[hubId];
    for (const name of layout.desktop_order) {
      if (!desktopOrder.includes(name)) desktopOrder.push(name);
    }
    const owners = byHub.get(hubId) ?? new Map<string, string | null>();
    for (const [sessionId, seat] of Object.entries(layout.placements)) {
      // At launch the computer may be offline. The remembered pin can
      // come from a different computer than the seat. In that case only
      // use the match if all remembered and listed rows agree.
      if (!owners.has(sessionId) && input.arranged?.size && input.held) {
        let remembered = false;
        for (const holder of input.held.hubs.values()) {
          const key = heldRowKey(holder, sessionId);
          const arrangement = input.arranged.get(key);
          if (!arrangement) continue;
          remembered = true;
          record(listed, sessionId, key);
          if (arrangement.from === hubId) record(owners, sessionId, key);
        }
        if (remembered && !owners.has(sessionId)) owners.set(sessionId, listed.get(sessionId) ?? null);
      }
      const owner = owners.get(sessionId);
      if (owner === null) continue;
      const key = owner ?? sessionId;
      if (!placements[key]) placements[key] = seat;
    }
  }
  return { placements, desktop_order: desktopOrder };
}

/**
 * What the laptop calls each session, by row key.
 *
 * A paired computer's listing carries the title its sidebar draws (the hub
 * catalog's `display_title`, folded into `session_name` on the way in). The
 * SSH census carries only the hmux session name, and for an agent that is the
 * worktree slug — `codex-14`, `feat/mobile` — which on the phone read as a
 * list of branches. So whichever route a row is drawn from, the laptop's word
 * for the session wins over hmux's, and the phone names it as the sidebar does.
 *
 * First computer wins, in listing order, for the same reason `mergeLayouts`
 * lets the first hub win: the same result on every redraw.
 */
function laptopTitles(
  hubs: readonly HubSessions[],
  hosts: HostListing,
): ReadonlyMap<string, string> {
  const titles = new Map<string, string>();
  // A row on a full Host's account has the title a person gave it on a
  // computer, whichever hub brings it: the Host knows only the name the agent
  // was started with. Else the Host's, since a computer's may be made up, and
  // a computer names what the Host does not.
  const rank = (hub: HubSessions, session: HubProbeSession): number => {
    if (hub.account) return 1;
    return session.presentation?.titleGiven && hosts.holder(hub, session) ? 0 : 2;
  };
  // Until the Hosts answer, two boxes can share a bare key. In that
  // case only the selected source can name the row and its actions.
  const ambiguous = new Set<string>();
  const said = hubs.flatMap((hub) => {
    const seen = new Set<string>();
    return hub.sessions.map((session) => {
      const key = hubSessionKey(hosts, hub, session);
      if (key === session.session_id && seen.has(key)) ambiguous.add(key);
      seen.add(key);
      return { hub, session, key };
    });
  });
  // Of two given titles the first by hub id, as a seat is picked.
  const given = [...said].sort((left, right) => left.hub.hubId.localeCompare(right.hub.hubId));
  for (const [turn, entries] of [given, said, said].entries()) {
    for (const { hub, session, key } of entries) {
      const name = session.session_name?.trim();
      if (!name || ambiguous.has(key) || rank(hub, session) !== turn) continue;
      if (!titles.has(key)) titles.set(key, name);
    }
  }
  return titles;
}

/** 어느 경로든 합친 목록의 한 줄로. */
function fromSource(
  source: UnifiedSource,
  seat: HubPlacement,
  titles: ReadonlyMap<string, string>,
): UnifiedRow {
  const key = rowKey(source.session.session_id, source.holder);
  const name = titles.get(key) ?? source.session.session_name?.trim();
  return {
    key,
    sessionId: source.session.session_id,
    title: name && name.length > 0 ? name : source.session.session_id,
    state: lifecycleState(source.session.lifecycle),
    agent: agentKind(source.session.provider_id),
    label: source.session.launch_program ?? source.session.provider_id,
    project: seat.project,
    branch: seat.branch ?? undefined,
    order: seat.order,
    source,
  };
}

/** 이 함수가 읽는 만큼의 허브 조회 결과. */
export interface HubSessions extends ListedBoxes {
  readonly turnClock?: TurnClock;
  readonly agentSpawn?: { version: 1; capabilities: string[] };
  readonly hubId: string;
  readonly hubLabel: string;
  readonly reachable: boolean;
  readonly sessions: readonly ListedHubSession[];
  /** The newest phone feature the computer serves, while this phone shows less (`phoneUpdate.ts`). */
  readonly newerPhoneFeature?: number;
  /** Server keys that wait on the person, which the computer takes an answer to. */
  readonly keyAsks?: readonly HubKeyAsk[];
  /** Starts that wait for the person to trust their folder, which it takes an answer to. */
  readonly folderQuestions?: readonly HubFolderQuestion[];
  /** The computer serves what its agents say to the person (`personalCommands.ts`). */
  readonly personal?: true;
  /** It takes what the person chose or filled in for an agent's question there. */
  readonly personalAnswers?: true;
  readonly personalSearchV1?: true;
  readonly secretV1?: true;
  readonly secretUntilV1?: true;
  /** It says which message is a newer version of which. */
  readonly messagesReplaceV1?: true;
  /** For a full Host's own hub, the account it runs as (#2247). */
  readonly account?: HostAccount | null;
}

/** What the listing reads: the census, the paired computers, and which full
 *  Host's own hub holds each source's account (`heldAccounts`). */
export interface ListingInput {
  readonly census: readonly CensusRow[];
  readonly hubs: readonly HubSessions[];
  readonly held?: HeldAccounts;
  /** What this phone kept of the computers' sidebars for the rows on a Host's
   *  account (`hostArrangement.ts`). */
  readonly arranged?: Arrangements;
}

/**
 * 열 수 있는 경로가 먼저고, 같은 상태면 직접 SSH가 먼저다. A full Host's own hub
 * comes before either: while it answers, its account's rows are its own, and a
 * server that brings the same rows is the way in only while it does not, and a
 * computer's row gives way to the one the Host answers with (`hostListing.ts`).
 */
function preferredSources(input: ListingInput, hosts: HostListing): UnifiedSource[] {
  const sources: UnifiedSource[] = [
    ...input.census.flatMap((row): UnifiedSource[] => {
      const holder = input.held?.servers.get(row.serverId);
      // While the Host's hub answers with its sessions, the account's rows are
      // its own, also a session it no longer lists that an older read of the
      // server still has (`HubCoverage::covers`).
      if (holder && hosts.serving.has(holder.hubId)) return [];
      return [{
        kind: "ssh",
        serverId: row.serverId,
        serverLabel: row.serverLabel,
        reachable: row.reachable,
        session: row.session,
        ...(holder ? { holder } : {}),
      }];
    }),
    ...input.hubs.flatMap((hub) =>
      hub.sessions.flatMap((session): UnifiedSource[] => {
        if (hosts.hidden(hub, session)) return [];
        const holder = hosts.holder(hub, session);
        const account = hosts.account(hub, session);
        const source: UnifiedSource = {
          kind: "hub",
          hubId: hub.hubId,
          hubLabel: hub.hubLabel,
          reachable: hub.reachable,
          session,
          ...(holder ? { holder } : {}),
          ...(account ? { account } : {}),
        };
        if (writablePlace(agentPlace(source), input)) source.personal = true;
        return [source];
      }),
    ),
  ];
  const own = new Set(input.hubs.filter((hub) => hub.account).map((hub) => hub.hubId));
  return sources.sort(
    (left, right) =>
      Number(sourceOpenable(right)) - Number(sourceOpenable(left)) ||
      Number(opensFromWork(right)) - Number(opensFromWork(left)) ||
      sourceRank(left, own) - sourceRank(right, own),
  );
}

/** Between sources that open alike: a full Host's own hub that answers, then
 *  direct SSH, then a computer's, then what a Host's hub that doesn't answer
 *  listed last. `own` are the Hosts' own hubs. */
function sourceRank(source: UnifiedSource, own: ReadonlySet<string>): number {
  if (source.kind === "ssh") return 1;
  if (!own.has(source.hubId)) return 2;
  return source.reachable ? 0 : 3;
}

/**
 * Which paired computer can answer about this session.
 *
 * Not "which list did the row come from". [`buildUnifiedListing`] prefers the
 * direct SSH entry when both routes are equally openable, so a row opened from
 * there would otherwise have no hub to ask — even though the same laptop is
 * paired and lists the very same session id one catalog over. Which transport
 * opened the terminal has nothing to do with which computer knows the repository.
 */
export function hubKnowing(routes: readonly RowRoute[]): string | undefined {
  return routes.find(({ hub, unique }) => !hub.account && unique)?.hub.hubId;
}

/** The paired computers among `hubs`: every hub but a full Host's own. */
function computers(hubs: readonly HubSessions[]): HubSessions[] {
  return hubs.filter((hub) => !hub.account);
}

/** The terminal a picture was pasted into, and who could save it. */
export interface PastedTerminal {
  /** The computers this phone reads, with the sessions each lists. */
  readonly hubs: readonly HubSessions[];
  /** The session as this screen listed it: its id, and its fence for a server. */
  readonly session: RemoteSession;
  /** The attachment's `terminal_epoch`: the process the person was looking at. */
  readonly terminalEpoch: string;
  /** Where the screen came from: a paired computer, or a server over this phone's SSH. */
  readonly screen?: { readonly kind: "hub" | "ssh"; readonly id: string };
}

/**
 * Rust `PasteAt`: the session a computer that saves a pasted picture itself
 * (`paste_images`, `StageSessionFileV2`) names it by.
 */
interface PasteAt {
  readonly boxId: string;
  readonly workspaceId: string;
  readonly terminalEpoch: string;
}

/** One way a pasted picture can go. */
export type PasteRoute =
  /** To a paired computer: with `at` it saves the paste itself, else it stages it by the session's id. */
  | { readonly via: "hub"; readonly hubId: string; readonly at?: PasteAt }
  /** To the server this phone reached over its own SSH, which saves it itself. */
  | { readonly via: "server"; readonly serverId: string };

/**
 * The ways a picture pasted into a session's terminal can go, the first
 * first. A screen that came over this phone's SSH asks its own server first.
 * Then the computer that lists the session ([`hubKnowing`]'s), else the one
 * the screen came from: it saves the paste itself where its row offers it
 * (`paste_images`), at the attached terminal, and otherwise stages it by the
 * session's id. Only a server whose Dure CLI predates pastes gives way to the
 * next. A computer this phone cannot reach now takes none, unless the screen
 * came from it. Empty when nothing would take it.
 */
export function pasteRoutes(pasted: PastedTerminal): readonly PasteRoute[] {
  // A computer that lists the session first; else a full Host's own hub the
  // screen came from, with its own row of it.
  const sessionId = pasted.session.session_id;
  const screenHub = pasted.screen?.kind === "hub" ? pasted.screen.id : undefined;
  // The computer the screen came from still carries it, whatever its last
  // check said.
  const reachable = pasted.hubs.filter((hub) => hub.reachable || hub.hubId === screenHub);
  const listed =
    listingKnowing(computers(reachable), sessionId) ??
    listingKnowing(reachable.filter((hub) => hub.hubId === screenHub), sessionId);
  const routes: PasteRoute[] = [];
  if (pasted.screen?.kind === "ssh") routes.push({ via: "server", serverId: pasted.screen.id });
  if (listed?.session.paste_images === true) {
    const at = { boxId: listed.session.box_id, workspaceId: listed.session.workspace_id, terminalEpoch: pasted.terminalEpoch };
    routes.push({ via: "hub", hubId: listed.hubId, at });
  } else {
    const hubId = listed?.hubId ?? screenHub;
    if (hubId !== undefined) routes.push({ via: "hub", hubId });
  }
  return routes;
}

/** The first computer that lists this session, with its row. */
function listingKnowing(
  hubs: readonly HubSessions[],
  sessionId: string,
): { readonly hubId: string; readonly session: HubProbeSession } | undefined {
  for (const hub of hubs) {
    const session = hub.sessions.find((row) => row.session_id === sessionId);
    if (session) return { hubId: hub.hubId, session };
  }
  return undefined;
}

/**
 * Whether the person muted this session's agent on a paired computer. The
 * computer that lists the session owns the flag; no catalog row means not
 * muted.
 */
export function notificationsMutedFor(
  hubs: readonly HubSessions[],
  sessionId: string,
): boolean {
  return computers(hubs).some((hub) =>
    hub.sessions.some(
      (session) =>
        session.session_id === sessionId &&
        session.presentation?.notificationsMuted === true,
    ),
  );
}

/** The seat of a row no computer placed: no group, project or order. */
const UNPLACED: HubPlacement = { desktop: "", project: "", order: 0 };

/**
 * 두 목록과 배치표를 받아 화면이 그릴 묶음으로.
 *
 * # 같은 세션이 두 목록에 있으면 열 수 있는 경로가 이긴다
 *
 * 둘 다 열리거나 둘 다 닫혔으면 직접 SSH 쪽이 먼저다. 한쪽만 열리면 그 경로를
 * 남긴다. 끊긴 직접 서버가 살아 있는 허브 경로까지 가리면 안 된다.
 */
export function buildUnifiedListing(
  input: ListingInput & { readonly layout: HubLayout },
): UnifiedListing {
  const { hubs, layout } = input;
  const accounts = hostListing(input);
  const titles = laptopTitles(hubs, accounts);
  const known = new Set(layout.desktop_order);
  const byDesktop = new Map<string, UnifiedRow[]>();
  const byHost = new Map<string, { holder: Holder; rows: UnifiedRow[] }>();
  const seen = new Set<string>();

  const place = (source: UnifiedSource): void => {
    const key = rowKey(source.session.session_id, source.holder);
    if (seen.has(key)) return;
    seen.add(key);
    const seat = layout.placements[key];
    if (seat && known.has(seat.desktop)) {
      const rows = byDesktop.get(seat.desktop);
      const row = fromSource(source, seat, titles);
      if (rows) rows.push(row);
      else byDesktop.set(seat.desktop, [row]);
      return;
    }
    // A row on a Host's account that no computer placed sits in its Host's
    // group, under the name the Host was paired with.
    const holder = source.holder;
    if (holder) {
      const host = byHost.get(holder.hubId) ?? { holder, rows: [] };
      host.rows.push({ ...fromSource(source, UNPLACED, titles), hostGroup: holder });
      byHost.set(holder.hubId, host);
      return;
    }
    // No seat, or a seat in a desktop the order no longer has (the laptop just
    // deleted it): either way not a place the phone brings back.
  };

  for (const source of preferredSources(input, accounts)) place(source);

  // 자리는 있는데 지금 어느 목록에도 없는 세션. 세션 수는 노출하지 않고,
  // 사용자가 만든 데스크탑 묶음을 남길 정도의 존재 여부만 기억한다.
  const remembered = new Set<string>();
  for (const [key, seat] of Object.entries(layout.placements)) {
    if (seen.has(key) || !known.has(seat.desktop)) continue;
    remembered.add(seat.desktop);
  }

  const groups: UnifiedGroup[] = [];
  for (const label of layout.desktop_order) {
    const rows = byDesktop.get(label) ?? [];
    // 줄도 없고 안 보이는 것도 없는 묶음은 머리글만 남는다. 빈 머리글이 서면
    // 사용자는 세션이 사라졌다고 읽는다.
    if (rows.length === 0 && !remembered.has(label)) continue;
    groups.push({
      label,
      rows: rows.sort((left, right) => left.order - right.order),
    });
  }
  // After the computers' groups, by the names the Hosts were paired with.
  const hosts = [...byHost.values()].sort(
    (left, right) =>
      left.holder.label.localeCompare(right.holder.label, "ko") ||
      left.holder.hubId.localeCompare(right.holder.hubId),
  );
  for (const host of hosts) groups.push({ label: host.holder.label, rows: host.rows });

  return { groups };
}


/** Work includes every row, with the seated rows first in sidebar order. */
export function allSessionRows(input: ListingInput & { readonly layout: HubLayout }): UnifiedRow[] {
  if (!input.layout.desktop_order.length) return flattenRows(input);
  const seated = buildUnifiedListing(input).groups.flatMap((group) => group.rows);
  const keys = new Set(seated.map((row) => row.key));
  return [...seated, ...flattenRows(input).filter((row) => !keys.has(row.key))];
}

/**
 * 묶음을 모를 때 쓰는, 묶지 않은 줄들.
 *
 * 노트북을 한 번도 페어링하지 않은 사람에게는 데스크탑이라는 것이 없다. 그 사람의
 * 화면을 [`buildUnifiedListing`] 으로 그리면 모든 줄이 "자리 없음" 으로 떨어져
 * 목록이 통째로 사라진다.
 *
 * 정렬은 예전 인구조사 화면 그대로다 — 붙을 수 있는 것 먼저, 그다음 기계 이름,
 * 그다음 세션 이름. 이 갈래에는 사이드바 순서라는 것이 없으므로 화면이 스스로
 * 정해야 하고, 폰을 꺼낸 사람이 찾는 것은 지금 도는 것이다.
 */
export function flattenRows(input: ListingInput): UnifiedRow[] {
  // 자리가 없으므로 자리 값은 빈 것으로 둔다. 화면은 `project` 가 비면 그 칸을
  // 그리지 않는다 — 여기서 그럴듯한 이름을 지어내면 그건 사용자가 만든 적 없는
  // 묶음 이름이 된다. A row on a Host's account still sits in its Host's group.
  const hosts = hostListing(input);
  const titles = laptopTitles(input.hubs, hosts);
  const rows: UnifiedRow[] = [];
  const seen = new Set<string>();
  for (const source of preferredSources(input, hosts)) {
    const key = rowKey(source.session.session_id, source.holder);
    if (seen.has(key)) continue;
    seen.add(key);
    const row = fromSource(source, UNPLACED, titles);
    rows.push(source.holder ? { ...row, hostGroup: source.holder } : row);
  }
  const openable = (row: UnifiedRow): boolean => sourceOpenable(row.source);
  const machine = (row: UnifiedRow): string =>
    row.source.kind === "ssh" ? row.source.serverLabel : row.source.hubLabel;
  return rows.sort((left, right) => {
    if (openable(left) !== openable(right)) return openable(left) ? -1 : 1;
    const byMachine = machine(left).localeCompare(machine(right), "ko");
    if (byMachine !== 0) return byMachine;
    const byTitle = left.title.localeCompare(right.title, "ko");
    if (byTitle !== 0) return byTitle;
    return left.sessionId.localeCompare(right.sessionId, "ko");
  });
}
