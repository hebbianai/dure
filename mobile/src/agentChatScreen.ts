import iconArrowUpRight from "./assets/icon-arrow-up-right.svg";
import { element, glyph } from "./dom";
import { t } from "./i18n";
import { listBack } from "./listBack";

interface AgentChatHeader {
  readonly title: string;
  readonly machine: string;
  /** What waits on the Work list its back opens (`waitingElsewhere`). */
  readonly waiting?: number;
}

interface AgentChatHeaderActions {
  readonly back: () => void;
  /** Opens the agent's own session, from a conversation with it. */
  readonly work?: () => void;
}

function renderAgentChatHeader(model: AgentChatHeader, actions: AgentChatHeaderActions): HTMLElement {
  const bar = element("header", "session__header session__header--center");
  const back = listBack(actions.back, model.waiting);
  const heading = element("div", "session__heading");
  heading.append(element("h1", "session__title", model.title));
  if (model.machine) heading.append(element("p", "agent-chat-screen__machine", model.machine));
  const icons = element("div", "session__icons");
  if (actions.work) {
    const work = element("button", "icon-tap");
    work.type = "button";
    work.setAttribute("aria-label", t("talk.work"));
    work.append(glyph(iconArrowUpRight, 20));
    work.addEventListener("click", actions.work);
    icons.append(work);
  }
  bar.append(back, heading, icons);
  return bar;
}

/**
 * The screen of an agent that is its chat alone: a header and its chat,
 * nothing else (`chatOnlyScreen.ts`). There is no terminal tab — a chat-owned
 * agent has no terminal, and an ended agent's is gone. The one page lives as
 * long as its chat: `show` changes only a header that says something else.
 */
export function createAgentChatPage(chat: (container: HTMLElement) => void) {
  const screen = element("div", "session agent-chat-screen");
  const body = element("div", "session__chat");
  screen.append(body);
  let actions: AgentChatHeaderActions;
  let header: HTMLElement | undefined;
  return {
    show(model: AgentChatHeader, next: AgentChatHeaderActions): HTMLElement {
      actions = next;
      const fresh = renderAgentChatHeader(model, {
        back: () => actions.back(),
        ...(next.work ? { work: () => actions.work?.() } : {}),
      });
      if (!header?.isEqualNode(fresh)) {
        header?.remove();
        header = fresh;
        screen.prepend(fresh);
      }
      chat(body);
      return screen;
    },
  };
}

export function renderAgentChatScreen(
  model: AgentChatHeader,
  { chat, ...actions }: AgentChatHeaderActions & { readonly chat: (container: HTMLElement) => void },
): HTMLElement {
  return createAgentChatPage(chat).show(model, actions);
}
