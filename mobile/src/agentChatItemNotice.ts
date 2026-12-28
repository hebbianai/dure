/**
 * Dure's notice a chat message is (#2012, #1799, #2790), as the paired
 * computer sends it beside the message (Rust `AgentChatItemNotice`,
 * `dure_hub_protocol::agent_chat`): what became of a Chat lead's child Runs,
 * who a message from an agent on another backend is from, or a move to
 * another account or provider. The phone applies the app's own bounds.
 * A kind or shape it doesn't know reads by its summary, the
 * computer's one English sentence, and without one as none: the message then
 * shows as it did before notices crossed.
 */

import type {
  AgentNoticeSenderV1,
  ChildOutcomeV1,
} from "@/lib/agents/chat/agentConversationTypes";
import { token } from "@/lib/agents/chat/agentConversationGuards";
import {
  CHILD_OUTCOMES,
  MAX_NOTICE_PARTS,
  noticePartName,
  parseNoticeSender,
} from "@/lib/agents/chat/agentNoticeContract";
import {
  parseTurnFailureReason,
  type TurnFailureReason,
} from "@/lib/agents/chat/turnFailureReason";
import { PROVIDER_IDS } from "@/lib/agents/providerCatalog";
import type { Provider } from "@/lib/agents/providerContracts";
import { asRecord as record, hasOnlyKeys } from "@/lib/payloadGuards";

/** One child Run's part: the name it was started under, and what became of it. */
interface AgentChatNoticePart {
  readonly name: string;
  readonly outcome: ChildOutcomeV1;
}

export type AgentChatItemNotice =
  | { readonly kind: "child_results"; readonly parts: readonly AgentChatNoticePart[] }
  | { readonly kind: "remote_message"; readonly sender: AgentNoticeSenderV1 }
  | { readonly kind: "account_move"; readonly stoppedBy?: TurnFailureReason }
  | { readonly kind: "provider_move"; readonly provider: Provider; readonly stoppedBy?: TurnFailureReason }
  | { readonly kind: "other"; readonly summary: string };

/** The notice the computer sent beside a message, or `undefined`. */
export function chatItemNotice(value: unknown): AgentChatItemNotice | undefined {
  const notice = record(value);
  if (!notice) return undefined;
  const known = knownNotice(notice);
  // A summary is one line of at most 512 bytes, as the computer bounds it.
  if (known || !token(notice.summary)) return known;
  return { kind: "other", summary: notice.summary };
}

function knownNotice(notice: Record<string, unknown>): AgentChatItemNotice | undefined {
  if (notice.kind === "child_results") return childResults(notice);
  if (notice.kind === "remote_message") {
    if (!hasOnlyKeys(notice, ["kind", "sender"])) return undefined;
    const sender = remoteSender(notice.sender);
    return sender && { kind: "remote_message", sender };
  }
  if (notice.kind === "account_move" || notice.kind === "provider_move") {
    const stoppedBy = parseTurnFailureReason(
      typeof notice.stopped_by === "string" ? notice.stopped_by : undefined,
    );
    const reason = stoppedBy ? { stoppedBy } : {};
    if (notice.kind === "account_move") {
      if (!hasOnlyKeys(notice, ["kind", "stopped_by", "summary"])) return undefined;
      return { kind: "account_move", ...reason };
    }
    if (
      !hasOnlyKeys(notice, ["kind", "provider", "stopped_by", "summary"]) ||
      (notice.stopped_by !== undefined && !token(notice.stopped_by))
    ) return undefined;
    const provider = PROVIDER_IDS.find((id) => id === notice.provider);
    return provider && { kind: "provider_move", provider, ...reason };
  }
  return undefined;
}

function childResults(notice: Record<string, unknown>): AgentChatItemNotice | undefined {
  if (
    !hasOnlyKeys(notice, ["kind", "parts"]) ||
    !Array.isArray(notice.parts) ||
    notice.parts.length === 0 ||
    notice.parts.length > MAX_NOTICE_PARTS
  )
    return undefined;
  const parts: AgentChatNoticePart[] = [];
  for (const value of notice.parts) {
    const part = record(value);
    if (
      !part ||
      !hasOnlyKeys(part, ["name", "outcome"]) ||
      !noticePartName(part.name) ||
      !CHILD_OUTCOMES.includes(part.outcome as ChildOutcomeV1)
    )
      return undefined;
    parts.push({ name: part.name, outcome: part.outcome as ChildOutcomeV1 });
  }
  return { kind: "child_results", parts };
}

/** The sender in the app's terms, read by the app's own reader. */
function remoteSender(value: unknown): AgentNoticeSenderV1 | undefined {
  const sender = record(value);
  if (!sender) return undefined;
  if (sender.remote === undefined) return parseNoticeSender(sender);
  const remote = record(sender.remote);
  if (!remote || !hasOnlyKeys(remote, ["profile_id", "agent_id", "name"])) return undefined;
  const { profile_id: profileId, agent_id: agentId, ...rest } = remote;
  return parseNoticeSender({ ...sender, remote: { ...rest, profileId, agentId } });
}
