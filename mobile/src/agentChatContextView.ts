import type { AgentChatTimeline } from "./agentChatTimelineWire";
import { contextUsage } from "./contextUsage";
import { element } from "./dom";

/** The chat survives a listing that replaces its header. Move the same
 * caption with it, even while the next page is on its way. */
export function contextCaption() {
  const caption = element("span", "agent-chat-screen__context");
  const separator = element("span", undefined, " · ");
  return {
    mount(body: HTMLElement) {
      const place = body.closest(".agent-chat-screen")?.querySelector(".agent-chat-screen__machine");
      if (place && !place.contains(caption)) {
        place.replaceChildren(element("span", "agent-chat-screen__name", place.textContent ?? ""), caption);
      }
    },
    show(page?: AgentChatTimeline) {
      const usage = contextUsage(page);
      if (usage?.warning) caption.replaceChildren(separator, usage.title);
      else caption.replaceChildren();
    },
  };
}
