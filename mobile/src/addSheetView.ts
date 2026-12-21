/** The + sheet opens New or the existing SSH host form. */

import iconChevronRight from "./assets/icon-chevron-right.svg";
import iconLayers from "./assets/icon-layers.svg";
import iconServer from "./assets/icon-server.svg";
import { element, glyph, sheetShell } from "./dom";
import { t } from "./i18n";

export interface AddSheetActions {
  readonly dismiss: () => void;
  /** Open New with the shared phone message box. */
  readonly startAgent: () => void;
  /** Open the form for a new SSH connection. */
  readonly addHost: () => void;
}

export function renderAddSheet(actions: AddSheetActions): HTMLElement {
  const { host, panel } = sheetShell(t("추가"), actions.dismiss, "sheet--tray sheet--add");

  const rows = element("div", "add-sheet__rows");
  rows.append(
    addRow(
      iconLayers,
      t("새 에이전트"),
      t("new.entryHint"),
      actions.startAgent,
    ),
    addRow(
      iconServer,
      t("SSH 호스트 추가"),
      t("호스트명·사용자·키로 새 연결을 만듭니다"),
      actions.addHost,
    ),
  );
  panel.append(rows);
  return host;
}

/** One row names its action and the next step. */
function addRow(icon: string, name: string, note: string, onPress: () => void): HTMLElement {
  const row = element("button", "add-sheet__row");
  row.type = "button";

  const lead = element("div", "add-sheet__lead");
  const mark = element("span", "add-sheet__mark");
  mark.append(glyph(icon, 18));
  const text = element("div", "add-sheet__text");
  text.append(element("span", "add-sheet__name", name), element("span", "add-sheet__note", note));
  lead.append(mark, text);

  row.append(lead, glyph(iconChevronRight, 16, "add-sheet__chevron"));
  row.addEventListener("click", onPress);
  return row;
}
