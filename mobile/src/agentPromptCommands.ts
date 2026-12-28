/**
 * The commands that send words to an agent: a prompt, through the paired
 * computer or straight to a server over SSH, and an answer to the approval
 * or the question the agent waits on. Each answers in one shape (`AgentPromptAnswer`): a
 * refusal is an answer, and an error means nothing was written.
 */

import type { AgentApprovalChoice } from "@/lib/agents/approvalRequest";
import type { AllowShown } from "./approvalUnshown";
import { invoke } from "./invokeCommand";
import type { ConversationRefusal } from "./conversationRefusalWire";
import type { ConversationSession } from "./ipc";
import type { RemoteSession } from "./sessions";

/** Rust `HubAgentPromptResult` (plus phone-local `ssh_agent_prompt` fields). */
export interface AgentPromptAnswer {
  state: "written_to_pty" | "waiting" | "refused" | "unknown"; // unknown: the answer was lost after writing may have started
  record_id?: string | null;
  terminal_epoch?: string | null;
  code?: ConversationRefusal | null;
  detail?: string | null;
  /** Only with `rate_limited`: how long until pictures may go again. */
  retry_after_ms?: number | null;
  prompt_while_working_negotiated?: boolean | null;
}

/** What a computer's row takes an answer to from the phone. Missing from older
 * computers. */
export interface AnswerOffers {
  /** The session's approvals (`AgentApprovalAnswerV1`). */
  approval_answer?: boolean;
  /** An option of its question (`AgentQuestionAnswerV1`). */
  question_answer?: boolean;
}

export const agentPromptCommands = {
  /**
   * Type one prompt into an agent that waits for input (`AgentPromptV1`), or
   * one with pictures (`AgentPromptV2`, only where the row has
   * `prompt_images`).
   *
   * The computer writes it only when the agent is idle, without attention, on
   * the expected process and conversation; otherwise the answer is a typed
   * refusal. An error means nothing was written; once the prompt has gone
   * out, a lost answer is the state `unknown`, never an error. With pictures
   * the prompt has gone out once the last picture is handed to the connection.
   */
  hubAgentPrompt: (
    hubId: string,
    session: ConversationSession,
    text: string,
    expectedTerminalEpoch: string,
    expectedConversationId?: string,
    pictures: readonly { readonly mediaType: string; readonly dataB64: string }[] = [],
    keepDuringHandover = false,
  ) =>
    invoke<AgentPromptAnswer>("hub_agent_prompt", {
      ...(keepDuringHandover && !pictures.length ? { keepDuringHandover } : {}),
      id: hubId,
      input: {
        ...session,
        text,
        expectedTerminalEpoch,
        expectedConversationId: expectedConversationId ?? null,
        ...(pictures.length > 0 ? { pictures } : {}),
      },
    }),

  /**
   * Answer the agent's pending approval with one offered choice
   * (`AgentApprovalAnswerV1`). The computer's Host writes the provider's keys
   * only while that exact approval is pending and no one has typed into the
   * terminal since it was raised; otherwise the answer is refused
   * `attention_changed` with nothing written. An Allow goes with what its card
   * showed. As for a prompt, an error means nothing was written and a lost
   * answer is the state `unknown`.
   */
  hubAgentApprovalAnswer: (
    hubId: string,
    session: ConversationSession,
    expectedTerminalEpoch: string,
    attentionId: string,
    choice: AgentApprovalChoice,
    shown: AllowShown | undefined,
  ) =>
    invoke<AgentPromptAnswer>("hub_agent_approval_answer", {
      id: hubId,
      input: { ...session, expectedTerminalEpoch, attentionId, choice, shown },
    }),

  /**
   * Answer the agent's pending question by picking `option`, its label as the
   * card shows it under `question` (`AgentQuestionAnswerV1`). The computer's
   * Host finds the option in the question it holds, and refuses as for an
   * approval's answer. Only where the row has `question_answer`.
   */
  hubAgentQuestionAnswer: (
    hubId: string,
    session: ConversationSession,
    expectedTerminalEpoch: string,
    attentionId: string,
    question: string,
    option: string,
  ) =>
    invoke<AgentPromptAnswer>("hub_agent_question_answer", {
      id: hubId,
      input: { ...session, expectedTerminalEpoch, attentionId, question, option },
    }),

  /**
   * Type one prompt into an agent on a server through its Host's admission,
   * over this phone's SSH connection: at an idle prompt, and during a turn
   * too with `acceptsInputWhileWorking`, the provider adapter's declaration
   * (`serverChatOffers`), which the Host honours only where the server
   * negotiates it. As for `hubAgentPrompt`, a refusal is an answer and an
   * error means nothing was written; `server_unreachable` says the SSH
   * connection itself failed.
   */
  sshAgentPrompt: (
    serverId: string,
    session: RemoteSession,
    text: string,
    expectedTerminalEpoch: string,
    expectedConversationId: string | undefined,
    { acceptsInputWhileWorking }: { readonly acceptsInputWhileWorking: boolean },
  ) =>
    invoke<AgentPromptAnswer>("ssh_agent_prompt", {
      serverId,
      session,
      text,
      expectedTerminalEpoch,
      expectedConversationId: expectedConversationId ?? null,
      acceptsInputWhileWorking,
    }),
};
