/**
 * An ended agent's last conversation, read only (#844): the conversation the
 * computer recorded for the agent when its session ended, as the desktop's
 * Work view shows it once the agent reads Exited (#820).
 *
 * It stands on the chats' own frame and log (`chatFrame.ts`,
 * `createTranscriptLog`). Where the composer stands, the closing line dates
 * the session and can lead to the person's conversation with a resting agent.
 * The transcript reads once when first shown and again when pulled.
 */

import "./chatView.css";
import { recoveryText } from "./agentRowText";
import type { ChatTranscript } from "./chat";
import type { CopyText } from "./chatCodeBlock";
import { createChatFrame } from "./chatFrame";
import type { AskImage } from "./chatImages";
import { createTranscriptLog } from "./chatLogRow";
import { element, loader } from "./dom";
import { ENDED_LINE, type EndedRead, endedRead } from "./endedChat";
import { t } from "./i18n";
import { resumeProblemText, type ResumeProblem } from "./sessionResume";
import type { ConversationTranscriptAnswer } from "./ipc";
import type { OpenProblem } from "./personalCommands";
import { relativeTime } from "./relativeTime";
import { createTalkAskArea } from "./talkAskArea";

export interface EndedChatOptions {
  /** Read the conversation the computer recorded, whole. */
  readonly fetch: () => Promise<ConversationTranscriptAnswer>;
  /** Read one image a message names. */
  readonly readImage?: AskImage;
  /** What a code block's copy button calls. */
  readonly copyText: CopyText;
  /** How an image's viewer takes the platform's Back while it is open. */
  readonly holdBack?: (close: () => void) => () => void;
  readonly shutdown?: string;
  /** When the agent was last active, as its row dates it. */
  readonly activityAt?: number;
  /** Since when the agent rests, for one whose computer put it to rest. */
  readonly restingSinceMs?: number;
  /** Opens Work, or returns why the conversation could not open. */
  readonly write?: () => { readonly name: string; readonly open: () => Promise<OpenProblem | undefined> } | undefined;
  readonly resume?: () => Promise<ResumeProblem | undefined>;
  /** Quiet unfinished-agent bar above the closed footer (#4859). */
  readonly unfinished?: () => HTMLElement | undefined;
  readonly now?: () => number;
}

export interface EndedChatController {
  listed?(): void;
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
  const closed = closedLine(options, (options.now ?? Date.now)());
  const unfinishedArea = options.unfinished
    ? createTalkAskArea({
        card: () => options.unfinished?.(),
        aboutChanged: () => {},
        resized: () => frame.followEnd(),
      })
    : undefined;
  const frame = createChatFrame({
    className: "ended-chat",
    top: older,
    ...(unfinishedArea ? { aboveComposer: [unfinishedArea.root] } : {}),
    closed: closed.line,
    refresh: () => void ask(),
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
  unfinishedArea?.paint();

  return {
    listed() {
      closed.listed?.();
      unfinishedArea?.paint();
    },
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
 * active; or that the agent rests, and for how long (#3928). */
export function closedLine(
  { shutdown, activityAt, restingSinceMs, write, resume }: Pick<EndedChatOptions, "shutdown" | "activityAt" | "restingSinceMs" | "write" | "resume">,
  now: number,
): { line: HTMLElement; listed?: () => void } {
  const line = element("p", "chat__closed");
  if (shutdown) {
    line.textContent = shutdown;
    return { line };
  }
  const resting = recoveryText({ restingSinceMs }, now);
  const state = element("span", undefined, resting ?? t("chat.ended"));
  line.append(state);
  if (!resting && resume) {
    state.textContent = t("sessions.recovery.ended");
    state.setAttribute("aria-live", "polite");
    const button = element("button", "pair-button pair-button--outline", t("terminal.recovery.resume"));
    button.type = "button";
    button.addEventListener("click", async () => {
      if (button.disabled) return;
      button.disabled = true;
      button.setAttribute("aria-busy", "true");
      button.textContent = t("terminal.recovery.resuming");
      state.textContent = t("sessions.recovery.ended");
      let problem: ResumeProblem | undefined;
      try {
        problem = await resume();
      } catch {
        problem = "failed";
      }
      if (!problem) return;
      if (problem === "refused") {
        state.textContent = resumeProblemText(problem);
        button.remove();
        return;
      }
      state.textContent = resumeProblemText(problem);
      button.textContent = t("terminal.recovery.resume");
      button.removeAttribute("aria-busy");
      button.disabled = false;
    });
    line.append(button);
    return { line };
  }
  const then = resting ? t("chat.restingWake") : activityAt !== undefined && relativeTime(activityAt, now);
  if (!then) return { line };
  const dot = element("span", undefined, "·");
  dot.setAttribute("aria-hidden", "true");
  const hint = element("span", undefined, then);
  line.append(dot, hint);
  if (resting && write) {
    const problem = element("span");
    problem.className = "chat__closed-problem";
    problem.setAttribute("role", "alert");
    problem.hidden = true;
    let gone = false;
    const button = element("button", "pair-button pair-button--outline");
    button.type = "button";
    button.addEventListener("click", async () => {
      const action = write();
      if (!action || button.disabled) return;
      button.disabled = true;
      button.setAttribute("aria-busy", "true");
      const busy = loader(16);
      button.prepend(busy);
      problem.hidden = true;
      const failure = await action.open();
      busy.remove();
      button.removeAttribute("aria-busy");
      button.disabled = false;
      if (failure) {
        problem.textContent = failure.text;
        problem.hidden = false;
        gone = failure.gone;
        // Nobody is left to write to, so no later listing brings the button back.
        if (gone) line.replaceChildren(problem);
      }
    });
    // Keep the same button and its in-flight state across listing changes.
    const listed = () => {
      if (gone) return;
      const action = write();
      if (action && !button.parentNode) {
        if (!button.disabled) button.textContent = t("chat.writeTo", { name: action.name });
        line.replaceChildren(state, problem, button);
      } else if (!action && button.parentNode) {
        line.replaceChildren(state, dot, hint);
      }
    };
    listed();
    return { line, listed };
  }
  return { line };
}
