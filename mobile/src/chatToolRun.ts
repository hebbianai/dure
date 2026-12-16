/**
 * A run of tool calls between two messages, as both chats draw it (a
 * terminal agent's and a chat-owned agent's) and as the desktop collapses
 * one: a quiet line saying what kind of work ran, or the call running now,
 * and how many calls failed. It opens onto each call by name and state.
 * Never a call's input or output: the phone receives neither.
 */

import iconWrench from "./assets/icon-wrench.svg";
import type { LogRow } from "./chatFrame";
import { foldedRow } from "./chatSummaryRow";
import { type ToolRun, type ToolRunCall, type ToolRunPart, toolLabel, toolRunLine, toolStateKey } from "./chatTools";
import { element, glyph } from "./dom";
import { t } from "./i18n";

// Literal t("…") calls keep every part visible to the catalog coverage scan.
function partText({ category, count }: ToolRunPart): string {
  switch (category) {
    case "read":
      return count === 1 ? t("chat.tools.read.one") : t("chat.tools.read.other", { n: count });
    case "edit":
      return count === 1 ? t("chat.tools.edit.one") : t("chat.tools.edit.other", { n: count });
    case "run":
      return count === 1 ? t("chat.tools.run.one") : t("chat.tools.run.other", { n: count });
    case "search":
      return count === 1 ? t("chat.tools.search.one") : t("chat.tools.search.other", { n: count });
    case "other":
      return count === 1 ? t("chat.tools.other.one") : t("chat.tools.other.other", { n: count });
  }
}

function part(text: string, modifier?: string): HTMLElement {
  return element("span", modifier ? `chat__summary-part chat__tools-${modifier}` : "chat__summary-part", text);
}

function fillCalls(list: HTMLElement, calls: readonly ToolRunCall[]): void {
  for (const call of calls) {
    const item = element("li", `chat__tools-call chat__tools-call--${call.state}`);
    item.append(
      element("span", "chat__tools-name", toolLabel(call.name)),
      element("span", "chat__tools-state", t(toolStateKey(call.state))),
    );
    list.append(item);
  }
}

function draw(run: ToolRun, opened: Set<string>, openKey: string): HTMLElement {
  const line = toolRunLine(run.calls);
  const parts =
    line.kind === "call"
      ? [
          part(line.label, line.running ? "live" : undefined),
          ...(line.running ? [part(t("chat.tools.state.running"))] : []),
        ]
      : line.parts.map((each) => part(partText(each)));
  if (line.failed > 0) {
    parts.push(
      part(line.failed === 1 ? t("chat.tools.failed.one") : t("chat.tools.failed.other", { n: line.failed }), "failed"),
    );
  }
  // The calls are listed once the run is opened: a long turn's run is drawn
  // again as each call joins it.
  const list = element("ul", "chat__tools-calls");
  const row = foldedRow({ icon: glyph(iconWrench, 14, "chat__summary-icon"), parts, body: [list] }, opened, openKey);
  const listed = () => {
    if (row instanceof HTMLDetailsElement && row.open && !list.hasChildNodes()) fillCalls(list, run.calls);
  };
  listed();
  row.addEventListener("toggle", listed);
  row.classList.add("chat__tools");
  return row;
}

/**
 * The log row for `run`. It is drawn again when a call joins it or one of its
 * calls changes state; `opened` holds the runs the person opened, by their
 * first call, so one stays open as it grows.
 */
export function toolRunRow(run: ToolRun, opened: Set<string>): LogRow {
  const openKey = `tools:${run.calls[0]?.key ?? ""}`;
  return {
    key: JSON.stringify(["tools", openKey, run.calls.map(({ name, state }) => [name, state])]),
    draw: () => draw(run, opened, openKey),
  };
}
