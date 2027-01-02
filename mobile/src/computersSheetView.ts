/** The sheet the Work list foot's computers entry opens: which computers
 * answer now, each with the servers whose agents it brings (#2824), and
 * pairing a computer or adding an SSH host. */

import iconChevronRight from "./assets/icon-chevron-right.svg";
import iconScan from "./assets/icon-scan.svg";
import iconServer from "./assets/icon-server.svg";
import { momentLabelIn } from "@/lib/ui/clockMoment";
import type { ServerReport } from "./census";
import { element, glyph, sheetShell } from "./dom";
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
  readonly qualified?: boolean;
  /** It answers now. */
  readonly connected: boolean;
  /** A server: the ID of the paired computer above it, which brings its agents. */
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
}

/** The paired computers, each followed by the servers whose agents it brings,
 * then this phone's SSH hosts, and whether each answers now. A server answers
 * while its computer does and its last read did. */
export function sheetComputers(state: ComputersState): SheetComputer[] {
  const places = state.places ?? [];
  const listed = new Set<string>();
  const asOf = (connected: boolean, place: PlaceReach | undefined) =>
    !connected && place?.readAtMs !== undefined ? { asOfMs: place.readAtMs } : {};
  return [
    ...sortHubs(state.hubs).flatMap((hub): SheetComputer[] => {
      const connected = !!state.hubSessions[hub.id]?.reachable;
      const servers = places
        .filter((place) => isServer(place.id) && placeOf(place.id).hubId === hub.id)
        .sort((a, b) => a.label.localeCompare(b.label, "ko") || a.id.localeCompare(b.id))
        .map((place): SheetComputer => {
          const answers = connected && place.reachable;
          const row = serverForBox(state.servers, hub.id, placeOf(place.id).boxId);
          if (row) listed.add(row.id);
          return { id: place.id, ...(row ? serverTitle(row) : { label: place.label }), connected: answers, via: hub.id, ...asOf(answers, place) };
        });
      const own = places.find((place) => place.id === hub.id);
      return [{ id: hub.id, label: hubListLabel(hub), connected, ...asOf(connected, own) }, ...servers];
    }),
    ...state.servers.filter(row => !listed.has(row.id)).map((server) => ({
      id: server.id, ...serverTitle(server), connected: !hostDown(state, server.id),
    })),
  ];
}

/** What the foot's computers entry says of the sheet's rows: how many answer,
 * and the name of what doesn't when it is one thing. A computer that can't be
 * reached takes its servers with it, so what is out counts by its root: a
 * computer or SSH host, or a server whose own computer answers. A name that a
 * row which answers also has (a computer paired twice) is not named. */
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

/** An SSH host is down when its own check failed, or the census asked it and it listed nothing. The census
 * never asks one a paired computer lists: that one answers through the computer. */
export function hostDown(state: Pick<ComputersState, "hostChecks" | "reports">, id: string): boolean {
  const check = state.hostChecks[id];
  const report = state.reports?.find((candidate) => candidate.server_id === id);
  return check ? !check.reachable : report !== undefined && report.outcome.state !== "listed";
}

function serverTitle(row: ServerRow) {
  const label = serverName(row);
  return { label, ...(label !== row.label && { qualified: true }) };
}

/** Computers shows its grants. Hosts also shows manual and unattributed rows. */
export function hostItems(state: Pick<ComputersState, "hubs" | "servers" | "hostChecks" | "reports">, grantedOnly = false) {
  const rows = grantedOnly
    ? state.servers.filter(server => state.hubs.some(hub => server.granted_by?.includes(hub.id)))
    : state.servers;
  return rows.map(server => ({
    id: server.id, ...serverTitle(server), endpoint: formatEndpoint(server), disconnected: hostDown(state, server.id),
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
      const label = element("span", "computers-sheet__label", computer.label);
      if (computer.qualified) label.classList.add("server-name--qualified");
      item.append(
        element("span", `computers-sheet__dot${computer.connected ? " computers-sheet__dot--on" : ""}`),
        label,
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
