/**
 * The provider move's wire shapes, as the paired computer sends them
 * (`dure_hub_protocol::provider_move`, #2857). Every word is read leniently: a
 * newer computer's is one this phone doesn't act on.
 */

import { invoke } from "./invokeCommand";
import type { SessionAccountChoice } from "./sessionAccountWire";

/** One login of the other provider. Only a plain yes makes it a choice. */
export interface ProviderMoveLogin
  extends Pick<
    SessionAccountChoice,
    "account_id" | "label" | "unnamed" | "usage" | "separate_limits" | "signed_out" | "login_expires_at_ms" | "outside_project"
  > {
  selectable?: boolean;
  /** Why it can't be chosen. */
  reason?: string | null;
}

export interface ProviderMoveOffer {
  agent_id: string;
  from_provider: string;
  to_provider: string;
  /** `goes_on`, `waits_for_message` or `when_turn_ends`. */
  after: string;
  /** What keeps the agent from moving at all: `plan` or `other_change`. */
  held?: string | null;
  logins: ProviderMoveLogin[];
  waiting?: { change_id: string; account_id?: string | null } | null;
  /** Why the last move that waited wasn't made. */
  ended?: string | null;
  /** That reason as a word: this phone's own sentence, where it has one. */
  ended_code?: string | null;
}

export interface ProviderMoveAnswer {
  outcome: string;
  offer?: ProviderMoveOffer | null;
  /** What the agent runs on now, and its session there. */
  provider?: string | null;
  session_id?: string | null;
  folder_operation_id?: string | null;
  detail?: string | null;
  code?: string | null;
}

export type ProviderMoveInput =
  | { kind: "read"; sessionId: string }
  | {
      kind: "move";
      sessionId: string;
      actionId: string;
      agentId: string;
      fromProvider: string;
      toProvider: string;
      accountId: string | null;
    }
  | { kind: "cancel"; sessionId: string; actionId: string; agentId: string; changeId: string };

export const providerMoveCommands = {
  /** The read, a press or its Cancel. Only for a row whose
   * `presentation.providerMove` offers it. */
  hubProviderMove: (hubId: string, input: ProviderMoveInput) =>
    invoke<ProviderMoveAnswer>("hub_provider_move", { id: hubId, input }),
};
