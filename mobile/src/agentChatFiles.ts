/**
 * The files a chat-owned agent's request changes, on its card (#2569), as the
 * desktop's card lists them (`PermissionFiles.tsx`): those outside the working
 * folder first, under words of their own, since they are why it asks.
 */

import { isUnsafeDisplayCharacter } from "@/lib/ui/visibleText";
import type { AgentChatFile, AgentChatPending } from "./agentChatPendingWire";
import { element } from "./dom";
import { type DiffRow, parseUnifiedDiff } from "./fileDiff";
import { diffRow } from "./fileDiffView";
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

// Match the hub's is_drawn_as_written for the contents of one diff line.
// A tab has a visible marker here. The sign of an empty context line is
// separate from its contents, so it cannot be a trailing content space.
const OTHER_SPACE = /(?! )\p{Zs}/u;
const RIGHT_TO_LEFT = /[\u0590-\u08ff\ufb1d-\ufdff\ufe70-\ufefe\u{10800}-\u{10fff}\u{1e800}-\u{1efff}]/u;

const emptyFile = ({ change, diff }: AgentChatFile) => diff === "" && (change === "add" || change === "delete");

function readableChange(file: AgentChatFile): boolean {
  const { change, diff } = file;
  if (!diff) return emptyFile(file);
  if (/^\n+$/.test(diff)) return false;
  return diff.split("\n").every((line) => {
    const content = change === "update" ? line.replace(/^[ +-]/, "") : line;
    return (
      !content.endsWith(" ") && !content.includes("[REDACTED]") &&
      !isUnsafeDisplayCharacter(content.replaceAll("\t", "→")) &&
      !OTHER_SPACE.test(content) && !RIGHT_TO_LEFT.test(content) &&
      line !== "GIT binary patch" && !line.startsWith("Binary files ")
    );
  });
}

/** The computer decides completeness. A card with even one diff also
 * needs a readable change for every file before it can attest to them. */
export function showsAllDiffs(pending: Permission): boolean {
  return (
    !pending.more_files &&
    !!pending.files?.length &&
    pending.files.every((file) => CHANGE_LABELS.has(file.change) && file.path.trim() && readableChange(file))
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

const FOLDED_LINES = 12;

/** Keep the tab itself in the selection. Its arrow is drawn by CSS. */
function changeRow(row: DiffRow): HTMLElement {
  if (!row.text.includes("\t")) return diffRow(row);
  const text = document.createDocumentFragment();
  row.text.split("\t").forEach((part, index) => {
    if (index > 0) text.append(element("span", "agent-chat__tab", "\t"));
    text.append(part);
  });
  return diffRow(row, text);
}

/** Keep the rows to reveal in drawing order. Only the opened paths survive a redraw. */
function cardChanges(paths: Set<string>, current: (request?: Permission) => boolean) {
  type Reveal = () => HTMLElement;
  const folded = new Set<Reveal>();
  let onReveal: (() => void) | undefined;

  const open = (changes: Iterable<Reveal>) => {
    if (!current()) return;
    let first: HTMLElement | undefined;
    for (const reveal of changes) {
      if (!folded.delete(reveal)) continue;
      const line = reveal();
      first ??= line;
    }
    if (!first) return;
    onReveal?.();
    first.focus({ preventScroll: true });
  };

  return {
    paths,
    fold(button: HTMLButtonElement, reveal: Reveal) {
      folded.add(reveal);
      button.addEventListener("click", () => open([reveal]));
    },
    showAll: () => open(folded),
    allOpen: (request: Permission) => current(request) && folded.size === 0,
    whenRevealed(listener: () => void) {
      onReveal = listener;
    },
  };
}

export type CardChanges = ReturnType<typeof cardChanges>;

function fileDiff(diff: string, path: string, changes: CardChanges): HTMLElement {
  const block = element("div", "agent-chat__diff");
  const { rows } = parseUnifiedDiff(diff, "approval");
  const count = rows.length;
  const folded = count > FOLDED_LINES && !changes.paths.has(path);
  // The first line that opening reveals can take the focus, in every redraw.
  const lines = rows.map((row, index) => {
    const line = changeRow(row);
    if (index === FOLDED_LINES) {
      line.tabIndex = -1;
      line.dataset.diffPath = path;
    }
    return line;
  });
  block.append(...(folded ? lines.slice(0, FOLDED_LINES) : lines));
  if (folded) {
    const show = element("button", "agent-chat__show-diff", t("agentChat.files.showAll", { count }));
    show.type = "button";
    show.setAttribute("aria-label", t("agentChat.files.showAllFor", { count, path }));
    changes.fold(show, () => {
      show.remove();
      block.append(...lines.slice(FOLDED_LINES));
      changes.paths.add(path);
      return lines[FOLDED_LINES];
    });
    block.append(show);
  }
  return block;
}

function fileRow(file: AgentChatFile, withDiffs: boolean, changes: CardChanges): HTMLElement {
  const row = element("li", "agent-chat__file");
  const places = element("span", "agent-chat__file-places");
  places.append(
    pathOf(file.path),
    ...place(t("agentChat.files.actualLocation"), file.target),
    ...place(t("agentChat.files.newLocation"), file.moved_to),
  );
  row.append(element("span", "agent-chat__file-note", changeLabel(file)), places);
  if (file.diff) {
    row.append(fileDiff(file.diff, file.path, changes));
  } else if (withDiffs) {
    const note = t(emptyFile(file) ? "agentChat.files.empty" : "agentChat.files.omitted");
    row.append(element("span", "agent-chat__file-note agent-chat__change-note", note));
  }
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

/** A changed file list invalidates the entire review, even under the same ID. */
export function openedDiffs() {
  let revision = 0;
  const byRequest = new Map<string, { version: string; paths: Set<string>; revision: number }>();
  return {
    forRequest(key: string, pending: Permission) {
      const version = JSON.stringify(pending);
      const previous = byRequest.get(key);
      const state = previous?.version === version
        ? previous
        : { version, paths: new Set<string>(), revision: ++revision };
      byRequest.set(key, state);
      const current = (request = pending) =>
        request === pending && byRequest.get(key) === state && JSON.stringify(pending) === version;
      return { ...requestFiles(pending, cardChanges(state.paths, current)), revision: state.revision };
    },
    keep(keys: readonly string[]) {
      const current = new Set(keys);
      for (const key of byRequest.keys()) if (!current.has(key)) byRequest.delete(key);
    },
  };
}

/** The files `pending` changes; none for a request that names no files. */
function requestFiles(pending: Permission, changes: CardChanges) {
  const withDiffs = pending.files?.some((file) => file.diff != null) === true;
  const render = (file: AgentChatFile) => fileRow(file, withDiffs, changes);
  const outside = outsideOf(pending);
  const inside = (pending.files ?? []).filter((file) => file.outside_workspace !== true);
  const more = pending.more_files ?? 0;
  // Only of a whole request is it known that the others are inside.
  const moreInside = more > 0 && (pending.whole === true || pending.whole_with_files === true);
  const rowsOutside = outside.map(render);
  const rowsInside = inside.map(render);
  if (moreInside) rowsInside.push(element("li", "agent-chat__file-more", t("agentChat.files.more", { count: more })));
  const groups = [
    ...group(element("p", "agent-chat__files-outside", t("agentChat.files.outside")), rowsOutside),
    ...group(
      outside.length > 0 ? element("p", "agent-chat__file-note", t("agentChat.files.inside")) : undefined,
      rowsInside,
    ),
    ...(more > 0 && !moreInside
      ? [element("p", "agent-chat__card-hint", t("agentChat.files.notListed", { count: more }))]
      : []),
  ];
  return { groups, changes };
}
