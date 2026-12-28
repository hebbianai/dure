/**
 * The surface a chat is drawn on: the scrolling message log, its status line
 * and the composer, with the behaviour both chats need from it.
 *
 * The session's Chat tab (`chatView.ts`) and a chat-owned agent's chat
 * (`agentChatView.ts`) read different conversations and act differently, but
 * they stand on the same frame. Its rules live here once:
 *
 * - **The log follows the end** while the person is at the end, and stays
 *   where they scrolled to otherwise.
 * - **A drawn message stays drawn.** When messages join the end and the
 *   oldest leave the front, only those rows change, so a selection or a
 *   copy menu on another message survives, and a person reading back keeps
 *   their place while rows above them leave.
 * - **The composer keeps its focus and selection** across the app's redraws.
 *   The app replaces its whole tree on every render; one frame lives as long
 *   as its chat and is mounted into each new tree.
 * - **One field holds the text and its controls**, the send button at its
 *   right end, and what is attached on a row above the text. The field grows
 *   with its text up to the stylesheet's cap and then scrolls; a press on the
 *   field's own edge puts the caret in it, and neither Send nor another
 *   control in it takes the keyboard down.
 * - **Pulling the log down asks again.**
 * - **A conversation that takes no message has no composer**: a line says
 *   why in its place (`closed`).
 */

import "./chatView.css";
import iconArrowUp from "./assets/icon-arrow-up.svg";
import { element, glyph } from "./dom";
import { t } from "./i18n";
import { attachPullToRefresh } from "./pullToRefresh";

/** Close enough to the end that new messages should keep it in view. */
const BOTTOM_SLACK_PX = 32;

/** One row of the log. A row stays drawn for as long as its key stays in place. */
export interface LogRow {
  /** Equal for rows that draw the same; keys may repeat. */
  readonly key: string;
  draw(): HTMLElement;
}

/**
 * How the drawn rows become `next` with as many as can staying drawn: the
 * first `dropped` leave, the next `kept` stay as the start of `next`, and any
 * drawn after them give way to the rest of `next`. As messages are appended
 * every row stays but the oldest that leave the window; a last row that
 * changed (a tool that finished) is drawn again alone. Undefined when no
 * drawn row can stay.
 */
export function logChange(
  drawn: readonly string[],
  next: readonly string[],
): { readonly dropped: number; readonly kept: number } | undefined {
  let best: { dropped: number; kept: number } | undefined;
  for (let dropped = 0; dropped < drawn.length; dropped++) {
    const most = Math.min(drawn.length - dropped, next.length);
    if ((best?.kept ?? 0) >= most) break;
    let kept = 0;
    while (kept < most && drawn[dropped + kept] === next[kept]) kept++;
    if (kept > (best?.kept ?? 0)) best = { dropped, kept };
  }
  return best;
}

export interface ChatFrameOptions {
  /** Extra classes on the frame. */
  readonly className?: string;
  /** What sits above the messages, under the pull mark (the "older" line). */
  readonly top: HTMLElement;
  /** What sits between the log and the composer, in order. */
  readonly aboveComposer?: readonly HTMLElement[];
  /** Controls inside the field, before the text. */
  readonly composerLeading?: readonly HTMLElement[];
  /** Controls inside the field, before the send button. */
  readonly composerControls?: readonly HTMLElement[];
  /** What sits at the very top of the field, above attachments and text (e.g. a reply quote). */
  readonly composerHeader?: HTMLElement;
  /** What is attached, inside the field on a row above the text. */
  readonly composerTray?: HTMLElement;
  /**
   * What stands where the composer stands, for a conversation that takes no
   * message: an ended agent's (#844). With it the frame has no composer.
   */
  readonly closed?: HTMLElement;
  /** Pull-to-refresh asks this. */
  readonly refresh: () => void;
}

export interface ChatFrame {
  readonly root: HTMLElement;
  readonly scroll: HTMLElement;
  /** The messages the conversation holds. */
  readonly list: HTMLElement;
  /** What is on its way or not yet a message, under the list. */
  readonly outgoing: HTMLElement;
  readonly status: HTMLElement;
  /** The composer's one line of feedback, read out as it changes. */
  readonly note: HTMLElement;
  readonly input: HTMLTextAreaElement;
  readonly send: HTMLButtonElement;
  /** Show `rows` in the log, keeping the rows already drawn where they stay. */
  showRows(rows: readonly LogRow[]): void;
  /**
   * Make a change above the end without moving what the person reads: a log
   * scrolled back keeps its first row in view still where it was.
   */
  keepPlace(change: () => void): void;
  /** Keep the newest message in view from now on. */
  pin(): void;
  /** Scroll to the end if the log follows it. */
  followEnd(): void;
  /** The person opened something in the log: what they see stays, and the log
   * follows the end only if that is still in view. */
  stay(): void;
  /** The row of message `seq` stays where it is on screen, whatever joins the
   * log over or under it, until this is asked with none. */
  hold(seq: number | undefined): void;
  /** Bring the row of message `seq` (`data-seq`) on screen, and the focus to it. */
  goTo(seq: number): void;
  /** Grow the field with its text. */
  fitInput(): void;
  /**
   * Show a standing line over the field, or none: what happens to a message
   * sent now. Not read out as it changes; the field names it as its
   * description instead.
   */
  showHint(text: string | undefined): void;
  /** Put the frame into `container`, keeping its place, focus and selection. */
  mount(container: HTMLElement): void;
  /** The chat was hidden: the person left the field. */
  release(): void;
}

/** Names each frame's hint, so its field can point at it. */
let frames = 0;

export function createChatFrame(options: ChatFrameOptions): ChatFrame {
  let pinned = true;
  let savedScrollTop = 0;
  /** The keys of the rows in `list`, one for one. */
  let drawnKeys: readonly string[] = [];
  /** The person was typing here; a re-render moving the field must not end that. */
  let wantsFocus = false;

  const root = element("section", options.className ? `chat ${options.className}` : "chat");
  const scroll = element("div", "chat__scroll");
  const pull = element("div", "home__pull chat__pull");
  pull.append(element("span", "home__pull-mark"));
  const list = element("div", "chat__messages");
  list.setAttribute("role", "log");
  list.setAttribute("aria-label", t("chat.messages"));
  const outgoing = element("div", "chat__outgoing");
  const status = element("p", "chat__status");
  scroll.append(pull, options.top, list, outgoing, status);

  const note = element("p", "chat__note");
  note.setAttribute("role", "status");
  const hint = element("p", "chat__hint");
  hint.id = `chat-hint-${++frames}`;
  hint.hidden = true;
  const composer = element("div", "chat__composer");
  const field = element("div", "chat__field");
  const input = element("textarea", "chat__input");
  input.rows = 1;
  input.setAttribute("aria-label", t("chat.composer.label"));
  input.setAttribute("aria-describedby", hint.id);
  const send = element("button", "chat__send");
  send.type = "button";
  send.append(glyph(iconArrowUp, 16));
  field.append(
    ...(options.composerHeader ? [options.composerHeader] : []),
    ...(options.composerTray ? [options.composerTray] : []),
    ...(options.composerLeading ?? []),
    input,
    ...(options.composerControls ?? []),
    send,
  );
  composer.append(field);
  root.append(
    scroll,
    ...(options.aboveComposer ?? []),
    ...(options.closed ? [options.closed] : [note, hint, composer]),
  );

  const rowOf = (seq: number) => list.querySelector<HTMLElement>(`:scope > [data-seq="${seq}"]`);
  /** The message whose row stays where it is (`hold`). */
  let heldSeq: number | undefined;
  const heldRow = () => (heldSeq === undefined ? undefined : (rowOf(heldSeq) ?? undefined));
  const stay = () => {
    if (!scroll.isConnected) return;
    savedScrollTop = scroll.scrollTop;
    pinned = scroll.scrollHeight - scroll.scrollTop - scroll.clientHeight < BOTTOM_SLACK_PX;
  };
  scroll.addEventListener("scroll", stay);
  input.addEventListener("focus", () => {
    wantsFocus = true;
  });
  input.addEventListener("blur", () => {
    // Moving the field into the next render's tree can blur it; the restore in
    // `mount` runs before this looks. A field still in the tree and still not
    // focused is one the person left.
    setTimeout(() => {
      if (input.isConnected && document.activeElement !== input) wantsFocus = false;
    }, 0);
  });
  // Send and the field's other controls must not take the keyboard down
  // with the text's focus; only the text area takes a press as its own.
  field.addEventListener("pointerdown", (event) => {
    if (event.target !== input && !(event.target instanceof HTMLInputElement)) event.preventDefault();
  });
  // The field is drawn larger than its text area: a press on its edge, beside
  // a control, is a press in the field.
  field.addEventListener("click", (event) => {
    if (event.target === field) input.focus();
  });
  attachPullToRefresh(scroll, pull, options.refresh, () => scroll.scrollTop);

  const followEnd = () => {
    if (pinned && !heldRow() && scroll.isConnected) scroll.scrollTop = scroll.scrollHeight;
  };
  // What the closing line says can grow and take room from the log, which
  // would then cover its last message. The composer's changes follow by themselves.
  if (options.closed && typeof ResizeObserver !== "undefined") new ResizeObserver(followEnd).observe(scroll);

  return {
    root,
    scroll,
    list,
    outgoing,
    status,
    note,
    input,
    send,
    showRows(rows) {
      const keys = rows.map((row) => row.key);
      const change = logChange(drawnKeys, keys);
      drawnKeys = keys;
      const focused = document.activeElement;
      const held = focused instanceof HTMLElement && list.contains(focused) ? focused : undefined;
      // A row can be drawn again around the same button, which lost the focus meanwhile.
      const keepFocus = () => {
        if (held && list.contains(held)) held.focus({ preventScroll: true });
      };
      if (!change) {
        list.replaceChildren(...rows.map((row) => row.draw()));
        keepFocus();
        return;
      }
      for (let index = 0; index < change.dropped; index++) list.firstElementChild?.remove();
      while (list.childElementCount > change.kept) list.lastElementChild?.remove();
      list.append(...rows.slice(change.kept).map((row) => row.draw()));
      keepFocus();
    },
    keepPlace(change) {
      const holding = heldRow();
      if (holding && scroll.isConnected) {
        const from = holding.getBoundingClientRect().top;
        change();
        const moved = (heldRow()?.getBoundingClientRect().top ?? from) - from;
        if (moved !== 0) scroll.scrollTop += moved;
        savedScrollTop = scroll.scrollTop;
        return;
      }
      if (pinned || !scroll.isConnected) {
        change();
        return;
      }
      // From the first row in view down: whichever of them stays is the anchor.
      const top = scroll.getBoundingClientRect().top;
      const shown = [...list.children].flatMap((row) => {
        const box = row.getBoundingClientRect();
        return box.bottom > top ? [{ row, top: box.top }] : [];
      });
      change();
      const anchor = shown.find(({ row }) => row.isConnected);
      if (!anchor) return;
      const moved = anchor.row.getBoundingClientRect().top - anchor.top;
      if (moved === 0) return;
      scroll.scrollTop += moved;
      savedScrollTop = scroll.scrollTop;
    },
    pin() {
      pinned = true;
    },
    followEnd,
    stay,
    hold(seq) {
      heldSeq = seq;
    },
    goTo(seq) {
      const row = rowOf(seq);
      if (!row) return;
      row.tabIndex = -1;
      row.focus({ preventScroll: true });
      row.scrollIntoView?.({ block: "center" });
    },
    fitInput() {
      input.style.height = "auto";
      input.style.height = `${input.scrollHeight}px`;
    },
    showHint(text) {
      // Emptied as well as hidden: a description reads a hidden line too.
      hint.textContent = text ?? "";
      hint.hidden = text === undefined;
    },
    mount(container) {
      // A container taken out of the document and put back lost the scroll too.
      if (root.parentElement === container && root.isConnected) return;
      // Read before the move: the app replaced the old tree already, and the
      // field may have lost focus with it, but its selection is still its own.
      const restore = wantsFocus;
      const start = input.selectionStart;
      const end = input.selectionEnd;
      const direction = input.selectionDirection;
      container.append(root);
      // After the caller's tree is in the document: a detached node has no
      // scroll position to restore and cannot take focus.
      queueMicrotask(() => {
        if (!scroll.isConnected) return;
        scroll.scrollTop = pinned ? scroll.scrollHeight : savedScrollTop;
        // Same task as the render that moved it, so the OS keyboard stays up.
        if (restore && document.activeElement !== input) {
          input.focus({ preventScroll: true });
          input.setSelectionRange(start, end, direction ?? undefined);
        }
      });
    },
    release() {
      wantsFocus = false;
    },
  };
}
