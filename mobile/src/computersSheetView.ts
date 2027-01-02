/** The sheet the Work list foot's computers entry opens: which computers
 * answer now, each with the servers it grants or lists, and
 * pairing a computer or adding an SSH host. */

import iconChevronRight from "./assets/icon-chevron-right.svg";
import iconScan from "./assets/icon-scan.svg";
import iconServer from "./assets/icon-server.svg";
import { momentLabelIn } from "@/lib/ui/clockMoment";
import type { ServerReport } from "./census";
import { element, glyph, sheetShell } from "./dom";
import type { HeldAccounts } from "./hostAccounts";
import { hubListLabel, sortHubs } from "./hubs";
import { currentLanguage, t } from "./i18n";
import type { HubRow, ServerRow } from "./ipc";
import type { PlaceReach } from "./personalInbox";
import { isServer, placeOf } from "./personalPlaces";
import { formatEndpoint, serverForBox, serverName } from "./servers";

/** A computer this phone paired with, a server one of them brings, or one of
 * this phone's SSH hosts. */
export interface SheetComputer {
  readonly id: string;
  readonly label: string;
  /** It answers now. */
  readonly connected: boolean;
  /** A server: the ID of the paired computer above it. */
  readonly via?: string;
  /** It can't be reached, and what its agents said was read then. */
  readonly asOfMs?: number;
}

/** What the sheet reads of the app's state. */
export interface ComputersState {
  readonly hubs: readonly HubRow[];
  readonly hubSessions: Readonly<Record<string, { readonly reachable: boolean } | undefined>>;
  readonly servers: readonly ServerRow[];
  readonly hostChecks: Readonly<Record<string, { readonly reachable: boolean } | undefined>>;
  readonly reports?: readonly ServerReport[];
  /** Whether each place the phone asks for what agents said answers (`PersonalInbox.reach`). */
  readonly places?: readonly PlaceReach[];
  /** Paired full-Host accounts so a computer's row gives way while the server's own hub answers. */
  readonly held?: HeldAccounts;
}

/** A shared server stands under one computer, but any of its granting
 * computers or the phone itself can reach it (#5650). */
export function sheetComputers(state: ComputersState): SheetComputer[] {
  const hubs = sortHubs(state.hubs);
  const isHubOn = (id: string) => !!state.hubSessions[id]?.reachable;
  const onlineHeld = new Set(
    hubs
      .filter(hub => isHubOn(hub.id))
      .flatMap(hub => state.held?.hubs.get(hub.id)?.hubId ?? []),
  );
  const places = state.places ?? [];
  const serverPlaces = places
    .filter(place => isServer(place.id))
    .map(place => ({ ...place, ...placeOf(place.id) }));
  const granted: SheetComputer[] = [];
  const standalone: SheetComputer[] = [];

  for (const server of state.servers) {
    const granters = hubs.filter(hub => server.granted_by?.includes(hub.id));
    const owner = granters.find(hub => isHubOn(hub.id)) ?? granters[0];
    const row = { id: server.id, label: serverName(server) };
    if (!owner) {
      standalone.push({ ...row, connected: !hostDown(state, server.id) });
      continue;
    }
    const heldBy = state.held?.servers.get(server.id)?.hubId;
    if (heldBy !== undefined && onlineHeld.has(heldBy)) continue;

    const boxId = server.computer_id ?? server.id;
    const granterIds = new Set(granters.map(hub => hub.id));
    const matches = serverPlaces.filter(place => place.boxId === boxId && granterIds.has(place.hubId));
    const onlineMatches = matches.filter(place => isHubOn(place.hubId));
    const connected = onlineMatches.some(place => place.reachable)
      // A grant with no listed agents on any online computer has no place to report a failed read.
      || (isHubOn(owner.id) && onlineMatches.length === 0 && !hostDown(state, server.id))
      || hostReached(state, server.id);
    granted.push({ ...row, connected, via: owner.id, ...asOf(connected, ...matches) });
  }

  return [
    ...hubs.flatMap((hub): SheetComputer[] => {
      const connected = isHubOn(hub.id);
      const servers = granted.filter(row => row.via === hub.id);
      for (const place of serverPlaces) {
        if (place.hubId !== hub.id || serverForBox(state.servers, hub.id, place.boxId)) continue;
        const heldBy = state.held?.boxes.get(hub.id)?.get(place.boxId)?.hubId;
        if (heldBy !== undefined && onlineHeld.has(heldBy)) continue;
        const answers = connected && place.reachable;
        servers.push({ id: place.id, label: place.label, connected: answers, via: hub.id, ...asOf(answers, place) });
      }
      servers.sort((a, b) => a.label.localeCompare(b.label, "ko") || a.id.localeCompare(b.id));
      const own = places.find((place) => place.id === hub.id);
      return [{ id: hub.id, label: hubListLabel(hub), connected, ...asOf(connected, own) }, ...servers];
    }),
    ...standalone,
  ];
}

function asOf(connected: boolean, ...places: (PlaceReach | undefined)[]) {
  if (connected) return {};
  const readings = places.flatMap(place => place?.readAtMs ?? []);
  return readings.length ? { asOfMs: Math.max(...readings) } : {};
}

/** Count every row that answers, including servers reached directly. When
 * naming the one thing that's away, group unreachable servers with their
 * offline computer. Skip a name shared by a connected row. */
export function footComputers(computers: readonly SheetComputer[]): {
  readonly paired: number;
  readonly connected: number;
  readonly away?: string;
} {
  const down = computers.filter((computer) => !computer.connected);
  const downIds = new Set(down.filter((computer) => computer.via === undefined).map((computer) => computer.id));
  const roots = down.filter((computer) => computer.via === undefined || !downIds.has(computer.via));
  const connected = computers.length - down.length;
  const named = roots.length === 1 && !computers.some((computer) => computer.connected && computer.label === roots[0].label);
  return {
    paired: computers.length,
    connected,
    ...(connected > 0 && named ? { away: roots[0].label } : {}),
  };
}

/** An unchecked host gives no evidence of direct reach while its computer is offline. */
function hostReached(state: ComputersState, id: string): boolean {
  const check = state.hostChecks[id];
  if (check !== undefined) return check.reachable;
  return state.reports?.find(report => report.server_id === id)?.outcome.state === "listed";
}

/** An SSH host is down when its own check failed, or the census asked it and it listed nothing. */
function hostDown(state: Pick<ComputersState, "hostChecks" | "reports">, id: string): boolean {
  const check = state.hostChecks[id];
  const report = state.reports?.find((candidate) => candidate.server_id === id);
  return check ? !check.reachable : report !== undefined && report.outcome.state !== "listed";
}

export function hostItems(state: Pick<ComputersState, "servers" | "hostChecks" | "reports">) {
  return state.servers.map(server => ({
    id: server.id, label: serverName(server), endpoint: formatEndpoint(server), disconnected: hostDown(state, server.id),
  }));
}

export interface ComputersSheetActions {
  readonly dismiss: () => void;
  /** Scan a computer's pairing QR. */
  readonly pair: () => void;
  /** Open the form for a new SSH connection. */
  readonly addHost: () => void;
}

export function renderComputersSheet(
  computers: readonly SheetComputer[],
  actions: ComputersSheetActions,
  nowMs = Date.now(),
): HTMLElement {
  const { host, panel } = sheetShell(t("컴퓨터"), actions.dismiss, "sheet--tray sheet--computers");
  if (computers.length > 0) {
    const list = element("ul", "computers-sheet__list");
    for (const computer of computers) {
      const item = element("li", `computers-sheet__computer${computer.via ? " computers-sheet__computer--server" : ""}`);
      item.dataset.id = computer.id;
      item.append(
        element("span", `computers-sheet__dot${computer.connected ? " computers-sheet__dot--on" : ""}`),
        element("span", "computers-sheet__label", computer.label),
        element("span", "computers-sheet__state", state(computer, nowMs)),
      );
      list.append(item);
    }
    panel.append(list);
  }
  const rows = element("div", "computers-sheet__rows");
  rows.append(
    actionRow(iconScan, t("컴퓨터 연결"), t("QR 스캔으로 연결"), actions.pair),
    actionRow(iconServer, t("SSH 호스트 추가"), t("호스트명·사용자·키로 새 연결을 만듭니다"), actions.addHost),
  );
  panel.append(rows);
  return host;
}

/** Whether it answers, or how old what its agents said is when it doesn't. */
function state(computer: SheetComputer, nowMs: number): string {
  if (computer.connected) return t("연결됨");
  if (computer.asOfMs === undefined) return t("연결 안 됨");
  return t("computers.asOf", { time: momentLabelIn(currentLanguage(), computer.asOfMs, nowMs) });
}

/** One row names its action and the next step. */
function actionRow(icon: string, name: string, note: string, onPress: () => void): HTMLElement {
  const row = element("button", "computers-sheet__row");
  row.type = "button";

  const lead = element("div", "computers-sheet__lead");
  const mark = element("span", "computers-sheet__mark");
  mark.append(glyph(icon, 18));
  const text = element("div", "computers-sheet__text");
  text.append(element("span", "computers-sheet__name", name), element("span", "computers-sheet__note", note));
  lead.append(mark, text);

  row.append(lead, glyph(iconChevronRight, 16, "computers-sheet__chevron"));
  row.addEventListener("click", onPress);
  return row;
}
