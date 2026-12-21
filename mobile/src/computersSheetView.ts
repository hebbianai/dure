/** The sheet the Work list foot's computers entry opens: which computers
 * answer now, and pairing a computer or adding an SSH host. */

import iconChevronRight from "./assets/icon-chevron-right.svg";
import iconScan from "./assets/icon-scan.svg";
import iconServer from "./assets/icon-server.svg";
import type { ServerReport } from "./census";
import { element, glyph, sheetShell } from "./dom";
import { HUB_SILENT, hubListLabel, sortHubs } from "./hubs";
import { t } from "./i18n";
import type { HubRow, ServerRow } from "./ipc";

/** A computer this phone paired with, or one of its SSH hosts. */
export interface SheetComputer {
  readonly id: string;
  readonly label: string;
  /** It answers now. */
  readonly connected: boolean;
  /** Closed cleanly without answering this phone (`HubClientError::Silent`). */
  readonly silent?: boolean;
}

/** What the sheet reads of the app's state. */
export interface ComputersState {
  readonly hubs: readonly HubRow[];
  readonly hubSessions: Readonly<Record<string, { readonly reachable: boolean } | undefined>>;
  readonly hubErrors?: Readonly<Record<string, string>>;
  readonly servers: readonly ServerRow[];
  readonly hostChecks: Readonly<Record<string, { readonly reachable: boolean } | undefined>>;
  readonly reports?: readonly ServerReport[];
}

/** The paired computers and this phone's SSH hosts, and whether each answers now. */
export function sheetComputers(state: ComputersState): SheetComputer[] {
  return [
    ...sortHubs(state.hubs).map((hub) => {
      const connected = !!state.hubSessions[hub.id]?.reachable;
      const silent = !connected && state.hubErrors?.[hub.id] === HUB_SILENT;
      return { id: hub.id, label: hubListLabel(hub), connected, ...(silent ? { silent: true } : {}) };
    }),
    ...state.servers.map((server) => ({ id: server.id, label: server.label, connected: !hostDown(state, server.id) })),
  ];
}

/** An SSH host is down when its own check failed, or the census asked it and it listed nothing. The census
 * never asks one a paired computer lists: that one answers through the computer. */
export function hostDown(state: Pick<ComputersState, "hostChecks" | "reports">, id: string): boolean {
  const check = state.hostChecks[id];
  const report = state.reports?.find((candidate) => candidate.server_id === id);
  return check ? !check.reachable : report !== undefined && report.outcome.state !== "listed";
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
): HTMLElement {
  const { host, panel } = sheetShell(t("컴퓨터"), actions.dismiss, "sheet--tray sheet--computers");
  if (computers.length > 0) {
    const list = element("ul", "computers-sheet__list");
    for (const computer of computers) {
      const item = element("li", "computers-sheet__computer");
      item.dataset.id = computer.id;
      item.append(
        element("span", `computers-sheet__dot${computer.connected ? " computers-sheet__dot--on" : ""}`),
        element("span", "computers-sheet__label", computer.label),
        element(
          "span",
          "computers-sheet__state",
          t(computer.connected ? "연결됨" : computer.silent ? "computers.state.notAnswering" : "연결 안 됨"),
        ),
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
