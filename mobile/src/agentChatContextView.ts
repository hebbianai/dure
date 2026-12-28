import type { AgentChatTimeline } from "./agentChatTimelineWire";
import { contextUsage } from "./contextUsage";
import { element } from "./dom";

/** The chat survives a listing that replaces its header. Move the same
 * caption with it, even while the next page is on its way. */
export function contextCaption() {
  const caption = element("span", "agent-chat-screen__context");
  const separator = element("span", undefined, " · ");
  let place: Element | undefined | null;
  return {
    mount(body: HTMLElement) {
      place = body.closest(".agent-chat-screen")?.querySelector(".agent-chat-screen__machine");
      if (caption.hasChildNodes()) place?.append(caption);
    },
    show(page?: AgentChatTimeline) {
      const usage = contextUsage(page);
      if (usage?.warning) {
        caption.replaceChildren(separator, usage.title);
        if (caption.parentElement !== place) place?.append(caption);
      } else {
        caption.remove();
        caption.replaceChildren();
      }
    },
  };
}
