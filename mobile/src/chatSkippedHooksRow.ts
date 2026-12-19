/**
 * The hooks a chat-owned agent's provider doesn't run because nobody has
 * approved them (#2614), as the desktop draws them (`ChatSkippedHooks`): one
 * quiet sentence that says so and where they can be reviewed, which opens onto
 * what each hook runs on, where it comes from and why it is left out.
 */

import type { SkippedHooks } from "@/lib/agents/chat/skippedHooks";
import iconWebhook from "./assets/icon-webhook.svg";
import { foldedRow } from "./chatSummaryRow";
import { element, glyph } from "./dom";
import { t } from "./i18n";

/** The row for `skipped`; `opened` and `key` as for `summaryRow`. */
export function skippedHooksRow({ count, hooks }: SkippedHooks, opened: Set<string>, key: string): HTMLElement {
  const sentence = t(count === 1 ? "chat.skippedHooks.one" : "chat.skippedHooks.other", { count });
  const list = element("ul", "chat__tools-calls");
  for (const { event, source, reason } of hooks) {
    list.append(
      element(
        "li",
        undefined,
        t("chat.skippedHooks.hook", {
          event,
          source: t(`chat.skippedHooks.source.${source}`),
          reason: t(`chat.skippedHooks.reason.${reason}`),
        }),
      ),
    );
  }
  const unnamed = count - hooks.length;
  if (hooks.length > 0 && unnamed > 0) list.append(element("li", undefined, t("chat.skippedHooks.more", { count: unnamed })));
  const row = foldedRow(
    {
      icon: glyph(iconWebhook, 14, "chat__summary-icon"),
      parts: [element("span", "chat__summary-part", sentence)],
      body: hooks.length > 0 ? [list] : [],
    },
    opened,
    key,
  );
  row.dataset.skippedHooks = "";
  return row;
}
