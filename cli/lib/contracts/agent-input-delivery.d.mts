/** Where one input to an agent's conversation landed. */
export type AgentInputDelivery = "sent" | "steered" | "queued";

/** Where `agent_conversation.deliver_input` says one input went, as its
 * sender reports it. Any other word is no delivery. */
export const DELIVERED: Readonly<Partial<Record<string, AgentInputDelivery>>>;

/** What became of one input: delivered, refused by its provider (`steered`
 * when it was a steer), unconfirmed, or refused by the backend with a code. */
export type AgentInputOutcome =
  | { readonly delivery: AgentInputDelivery }
  | { readonly failed: true; readonly steered: boolean }
  | { readonly uncertain: true }
  | { readonly refused: string };

/** The fields of a kept input (`agent_conversation.inspect_input`'s `input`
 * with its receipt's fields, or a write's receipt) the rule reads. */
export interface AgentInputRecord {
  readonly kind: "turn" | "queued";
  readonly state: string;
  readonly intent: { readonly clientMessageId: string; readonly turnId: string };
}

export function isTurnBoundaryRefusal(code: string): boolean;

export function agentInputOutcome(
  input: AgentInputRecord,
  sent: { readonly clientMessageId: string; readonly turnId: string | null },
): AgentInputOutcome;

export function settleAgentInput(
  outcome: AgentInputOutcome,
  steps: {
    readonly kept: () => Promise<AgentInputOutcome | null>;
    readonly enqueue: () => Promise<AgentInputOutcome>;
  },
): Promise<AgentInputOutcome>;
