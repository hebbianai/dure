/**
 * An ended agent's last conversation, read only (#844): the conversation the
 * computer recorded for the agent when its session ended, as the desktop's
 * Work view shows it once the agent reads Exited (#820).
 *
 * It stands on the chats' own frame and log (`chatFrame.ts`,
 * `createTranscriptLog`). Where the composer stands, one quiet line says the
 * session ended and when the agent was last active. Nothing in it moves, so
 * it reads once when first shown and again when pulled, and never polls or
 * watches.
 */

import "./chatView.css";
import type { ChatTranscript } from "./chat";
import type { CopyText } from "./chatCodeBlock";
import { createChatFrame } from "./chatFrame";
import type { AskImage } from "./chatImages";
import { createTranscriptLog } from "./chatLogRow";
import { element, loader } from "./dom";
import { ENDED_LINE, type EndedRead, endedRead } from "./endedChat";
import { t } from "./i18n";
import type { ConversationTranscriptAnswer } from "./ipc";
import { relativeTime } from "./relativeTime";

export interface EndedChatOptions {
  /** Read the conversation the computer recorded, whole. */
  readonly fetch: () => Promise<ConversationTranscriptAnswer>;
  /** Read one image a message names. */
  readonly readImage?: AskImage;
  /** What a code block's copy button calls. */
  readonly copyText: CopyText;
  /** Opens a page a message links to in the system browser. */
  readonly openLink: (url: string) => void;
  /** How an image's viewer takes the platform's Back while it is open. */
  readonly holdBack?: (close: () => void) => () => void;
  /** When the agent was last active, as its row dates it. */
  readonly activityAt?: number;
  readonly now?: () => number;
}

export interface EndedChatController {
  mount(container: HTMLElement): void;
  /** Reads the conversation the first time it is shown. */
  setVisible(visible: boolean): void;
  dispose(): void;
}

export function createEndedChatView(options: EndedChatOptions): EndedChatController {
  let transcript: ChatTranscript | undefined;
  /** The last read's outcome; none before the first one ends. */
  let read: EndedRead | undefined;
  let reading = false;
  let asked = false;
  let disposed = false;

  const older = element("p", "chat__older", t("chat.older"));
  const frame = createChatFrame({
    className: "ended-chat",
    top: older,
    closed: closedLine(options.activityAt, (options.now ?? Date.now)()),
    refresh: () => void ask(),
    openLink: options.openLink,
  });
  const log = createTranscriptLog(frame, older, options);

  const paintStatus = () => {
    const parts: Node[] = [];
    if (reading && transcript === undefined) {
      parts.push(loader(12), element("span", undefined, t("chat.loading")));
    } else if (read && read.kind !== "shown") {
      parts.push(element("span", undefined, t(ENDED_LINE[read.kind])));
      if (read.kind === "unread") {
        const retry = element("button", "chat__meta-action", t("chat.retry"));
        retry.type = "button";
        retry.addEventListener("click", () => void ask());
        parts.push(retry);
      }
    }
    frame.status.replaceChildren(...parts);
    frame.status.hidden = parts.length === 0;
  };

  /** One read at a time. A read that fails keeps what is shown. */
  async function ask(): Promise<void> {
    if (reading || disposed) return;
    reading = true;
    paintStatus();
    let next: EndedRead;
    try {
      next = endedRead(transcript, await options.fetch());
    } catch {
      next = { kind: "unread" };
    }
    reading = false;
    if (disposed) return;
    read = next;
    if (next.kind === "shown") {
      transcript = next.transcript;
      if (next.changed) log.show(transcript);
    } else if (next.kind !== "unread") {
      transcript = undefined;
      log.show(undefined);
    }
    paintStatus();
    frame.followEnd();
  }

  log.show(undefined);
  paintStatus();

  return {
    mount(container) {
      frame.mount(container);
    },
    setVisible(visible) {
      if (!visible || asked) return;
      asked = true;
      void ask();
    },
    dispose() {
      disposed = true;
      log.dispose();
    },
  };
}

/** Where the composer stands: the session ended, and when the agent was last
 * active. */
function closedLine(activityAt: number | undefined, now: number): HTMLElement {
  const line = element("p", "chat__closed");
  line.append(element("span", undefined, t("chat.ended")));
  if (activityAt !== undefined) {
    const dot = element("span", undefined, "·");
    dot.setAttribute("aria-hidden", "true");
    line.append(dot, element("span", undefined, relativeTime(activityAt, now)));
  }
  return line;
}
