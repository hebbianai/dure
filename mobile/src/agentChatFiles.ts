/**
 * The files a chat-owned agent's request changes, on its card (#2569), as the
 * desktop's card lists them (`PermissionFiles.tsx`): those outside the working
 * folder first, under words of their own, since they are why it asks.
 */

import type { AgentChatFile, AgentChatPending } from "./agentChatPendingWire";
import { element } from "./dom";
import { t } from "./i18n";

type Permission = AgentChatPending & { kind: "permission" };

const outsideOf = (pending: Permission) => (pending.files ?? []).filter((file) => file.outside_workspace === true);

const CHANGE_LABELS: ReadonlyMap<string, string> = new Map([
  ["add", "agentChat.files.add"],
  ["update", "agentChat.files.update"],
  ["delete", "agentChat.files.delete"],
]);

/** Whether the card shows every file outside the working folder of a request
 * that is whole only with them, and says what happens to each. They are all
 * drawn, never folded away. */
export function showsFilesOutside(pending: Permission): boolean {
  const outside = outsideOf(pending);
  return (
    pending.whole_with_files === true &&
    outside.length > 0 &&
    outside.every((file) => CHANGE_LABELS.has(file.change))
  );
}

const changeLabel = (file: AgentChatFile) =>
  t(file.moved_to ? "agentChat.files.move" : (CHANGE_LABELS.get(file.change) ?? "agentChat.files.update"));

/** A path, whole, and read out as one. Where it needs more than a line it breaks after a folder,
 * and inside a name only when that is longer than a line. Its folders keep
 * their order whatever letters they are written in. */
function pathOf(path: string): HTMLElement {
  const node = element("code", "agent-chat__file-path");
  node.dir = "ltr";
  const drawn = element("span");
  drawn.setAttribute("aria-hidden", "true");
  const names = path.split("/");
  names.forEach((name, index) => {
    const part = element("span", "agent-chat__file-part");
    part.append(element("bdi", undefined, name), ...(index < names.length - 1 ? ["/"] : []));
    drawn.append(part);
  });
  node.append(element("span", "agent-chat__file-spoken", path), drawn);
  return node;
}

function place(label: string, path: string | null | undefined): HTMLElement[] {
  if (!path) return [];
  const line = element("span", "agent-chat__file-note", `${label} `);
  line.append(pathOf(path));
  return [line];
}

function fileRow(file: AgentChatFile): HTMLElement {
  const row = element("li", "agent-chat__file");
  const places = element("span", "agent-chat__file-places");
  places.append(
    pathOf(file.path),
    ...place(t("agentChat.files.actualLocation"), file.target),
    ...place(t("agentChat.files.newLocation"), file.moved_to),
  );
  row.append(element("span", "agent-chat__file-note", changeLabel(file)), places);
  return row;
}

function group(heading: HTMLElement | undefined, rows: HTMLElement[]): HTMLElement[] {
  if (rows.length === 0) return [];
  const list = element("ul", "agent-chat__files");
  list.append(...rows);
  const section = element("div", "agent-chat__file-group");
  section.append(...(heading ? [heading] : []), list);
  return [section];
}

/** The files `pending` changes; none for a request that names no files. */
export function requestFiles(pending: Permission): HTMLElement[] {
  const outside = outsideOf(pending);
  const inside = (pending.files ?? []).filter((file) => file.outside_workspace !== true);
  const more = pending.more_files ?? 0;
  // Only of a whole request is it known that the others are inside.
  const moreInside = more > 0 && (pending.whole === true || pending.whole_with_files === true);
  const rowsInside = inside.map(fileRow);
  if (moreInside) rowsInside.push(element("li", "agent-chat__file-more", t("agentChat.files.more", { count: more })));
  return [
    ...group(element("p", "agent-chat__files-outside", t("agentChat.files.outside")), outside.map(fileRow)),
    ...group(
      outside.length > 0 ? element("p", "agent-chat__file-note", t("agentChat.files.inside")) : undefined,
      rowsInside,
    ),
    ...(more > 0 && !moreInside
      ? [element("p", "agent-chat__card-hint", t("agentChat.files.notListed", { count: more }))]
      : []),
  ];
}
