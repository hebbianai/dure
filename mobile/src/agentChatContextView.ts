import type { AgentChatTimeline } from "./agentChatTimelineWire";
import { contextUsage } from "./contextUsage";
import { element } from "./dom";
import { REPORT_MS, renderToast } from "./toast";

/** A neutral note belongs to the reading that was tapped. Keep it above
 * the growing field and take it down if that reading goes away. */
export function contextButton(send: HTMLButtonElement) {
  const button = element("button", "agent-chat__context");
  button.type = "button";
  let note: HTMLElement | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const dismiss = () => {
    clearTimeout(timer);
    note?.remove();
    note = undefined;
  };

  return (page?: AgentChatTimeline) => {
    const usage = contextUsage(page);
    if (!usage?.warning) {
      dismiss();
      button.remove();
      return;
    }
    const { title, detail, percent } = usage;
    const label = `${title}. ${detail}`;
    if (button.getAttribute("aria-label") !== label) dismiss();
    button.setAttribute("aria-label", label);
    button.style.setProperty("--used", `${percent}%`);
    button.onclick = () => {
      dismiss();
      note = renderToast({ title, detail, tone: "neutral" }, { dismiss });
      button.parentElement?.append(note);
      timer = setTimeout(dismiss, REPORT_MS);
    };
    if (!button.parentElement) send.before(button);
  };
}
