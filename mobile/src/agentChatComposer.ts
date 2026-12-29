/** The message box in an agent's Chat. Keep returned replies apart from
 * other words until the computer has settled each press. */
import type { AgentChatActionAnswer } from "./ipc";
import { agentDraft, before, type ReplyKey, type Unsent } from "./personalKept";

interface Composer {
  readonly key?: ReplyKey;
  readonly input: HTMLTextAreaElement;
  readonly send: HTMLButtonElement;
  available(): boolean;
  canSend(text: string): boolean;
  paintComposer(): void;
  actionId(): string;
  explain(key: "agentChat.uncertain" | "chat.returned.identityChanged" | "chat.returned.notSent"): void;
  clearReplyNote(): void;
  submit(text: string, retry?: Unsent): Promise<{ result?: AgentChatActionAnswer; giveBack: boolean } | undefined>;
  settled(): void;
}

export function bindAgentComposer(view: Composer) {
  const { input, send } = view;
  const box = view.key && agentDraft(view.key);
  let returned: Unsent | undefined;

  function restoreReply(keepRefusal = false) {
    if (!view.available() || returned) return;
    const draft = box?.read();
    if (!draft) return;
    returned = draft.replies?.[0];
    if (returned) {
      if (input.value) box?.write({ ...draft, text: input.value });
      input.value = returned.edited ?? returned.text;
      if (returned.conversationChanged) view.explain("chat.returned.identityChanged");
      else if (returned.uncertain) view.explain("agentChat.uncertain");
      else if (!keepRefusal) view.explain("chat.returned.notSent");
    } else if (!input.value) input.value = draft.text;
    view.paintComposer();
  }

  function settleReply(next?: Unsent, keepRefusal = false) {
    const draft = box?.read();
    if (!draft?.replies?.length) return;
    const rest = draft.replies.slice(1);
    box?.write({ text: before(draft.text, input.value), replies: next ? [next, ...rest] : rest });
    input.value = "";
    returned = undefined;
    restoreReply(keepRefusal);
  }

  /** A recovery action has its own words and cannot settle the box's reply. */
  async function sendWords(text: string, reply?: Unsent) {
    const outcome = await view.submit(text, reply);
    if (!outcome) return;
    const { result, giveBack } = outcome;
    if (reply) {
      if (result?.state === "done") settleReply();
      else if (result?.state !== "refused") settleReply({ ...reply, uncertain: true });
      else if (result.code === "conversation_changed") settleReply({ text, conversationChanged: true });
      else {
        // Only a provider rejection here follows a lookup of the press.
        // Other refusals cannot settle an earlier attempt whose receipt was lost.
        const rejected = result.code === "rejected";
        const next = rejected ? { text, interactionSessionId: reply.interactionSessionId } : reply;
        const hasReason = !!(result.reason || (rejected ? result.detail?.trim() : result.code));
        settleReply(next, hasReason);
      }
    } else {
      if (giveBack) input.value = before(text, input.value);
      const draft = box?.read();
      if (draft && !returned) box?.write({ ...draft, text: input.value });
      restoreReply();
    }
    view.settled();
  }

  send.addEventListener("click", () => {
    const text = input.value;
    if (!view.canSend(text)) return;
    const draft = box?.read();
    let reply: Unsent | undefined;
    if (returned || draft?.text) {
      // Only the original words reuse the press and its conversation. An
      // earlier edit must not replace the words actually sent after undo.
      const original = returned?.text === text ? returned : undefined;
      reply = {
        text,
        clientId: original?.clientId || view.actionId(),
        interactionSessionId: original?.interactionSessionId,
        uncertain: original?.clientId ? original.uncertain : undefined,
      };
      if (draft) {
        // Closing Chat can lose the receipt. Mark the stored copy until
        // the outcome replaces it, even when retrying the same press.
        const rest = draft.replies?.slice(returned ? 1 : 0) ?? [];
        box?.write({ text: returned ? draft.text : "", replies: [{ ...reply, uncertain: true }, ...rest] });
      }
    }
    input.value = "";
    void sendWords(text, reply);
  });
  input.addEventListener("input", () => {
    if (input.value === "") view.clearReplyNote();
    const draft = box?.read();
    if (draft && view.available()) {
      if (returned) {
        if (input.value === "") settleReply();
        else box?.write({ ...draft, replies: [{ ...returned, edited: input.value }, ...(draft.replies?.slice(1) ?? [])] });
      } else box?.write({ ...draft, text: input.value });
    }
    view.paintComposer();
  });
  return { restoreReply, sendWords };
}
