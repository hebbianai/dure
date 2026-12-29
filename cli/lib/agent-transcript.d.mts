import type { LostAnswer } from "./contracts/agent-session-exit.mjs";

export const AGENT_TRANSCRIPT_ENTRY_LIMITS: readonly [20, 50];
/** The most messages one provider read may hold to be projected. */
export const AGENT_TRANSCRIPT_MAX_ENTRIES: 10_000;

export type AgentTranscriptEntryLimit = number | null;

export interface AgentTranscriptCursorV1 {
  epoch: string;
  sequence: number;
}

export interface AgentTranscriptReadRequestV1 {
  schemaVersion: 1;
  interactionSessionId: string;
  direction: "tail" | "before";
  cursor: AgentTranscriptCursorV1 | null;
  limit: number;
}

export interface AgentTranscriptBindingV1 {
  agentId: string;
  providerId: string;
  interactionSessionId: string;
  timelineEpoch: string;
  historyComplete: boolean;
  source:
    | { kind: "canonical_timeline" }
    | { kind: "provider_transcript"; conversationId: string };
}

export interface ProviderConversationTranscriptV1 {
  schemaVersion: 1;
  provider: string;
  conversationId: string;
  historyComplete: boolean;
  /** Latest provider-marked final answer; absent on older desktop adapters. */
  finalResponse?: string | null;
  entries: Array<{
    role: "user" | "agent";
    text: string;
    /** What the person attached to their message; absent when nothing. */
    attachments?: ProviderTranscriptAttachmentV1[];
    /** What the entry is when neither the person nor the agent said it. */
    origin?: TranscriptEntryOriginV1;
  }>;
}

/** An image a person attached to a message, by where the provider's
 * transcript holds it (`dure-provider-transcript`): the `index`th image of
 * the record that starts at byte `record`. Never its bytes. */
export interface ProviderTranscriptAttachmentV1 {
  kind: "image";
  record: number;
  index: number;
  /** Empty when the provider named none. */
  mediaType: string;
  /** Decoded; 0 for an image the record does not hold inline. */
  byteSize: number;
  /** The pixel size its header names; absent when it names none. */
  width?: number;
  height?: number;
  /** The number of the `[Image #N]` token for it in the message text. */
  pasteId?: number;
}

/** The provider conversation a transcript in the shared shape was read from:
 * by this desktop, or, for a Chat session, by the backend that owns it. */
export type ProviderTranscriptSource = {
  kind: "local";
  agentId: string;
  provider: string;
  conversationId: string;
};

/** A conversation whose native CLI transcript this desktop reads itself. */
export type NativeAgentTranscriptSource = ProviderTranscriptSource & {
  provider: "claude" | "codex" | "pi" | "antigravity";
};

export type NativeAgentTranscriptSourceResolution =
  | NativeAgentTranscriptSource
  | { kind: "remote" | "identity_unavailable" | "unsupported" };

/** Dure's own prompt telling the agent to read its inbox, which the provider
 * records as the user's message. */
export interface InboxWakeOriginV1 {
  kind: "inbox_wake";
  /** The delivery the prompt names, which the backend finds its messages by. */
  reference: string;
  /** How many messages it stands for: one, or a digest's whole backlog. */
  messages: number;
}

/** The summary the provider wrote when it compacted the conversation. */
export interface ConversationSummaryOriginV1 {
  kind: "conversation_summary";
  /** When, as the provider recorded it; absent when it recorded no time. */
  recordedAt?: string;
  /** What had it do so: the person, with a command, or the provider itself.
   * Absent when neither is known. */
  trigger?: "manual" | "auto";
  /** The command the person typed for it, with what they told it to keep;
   * it is no entry of its own. */
  command?: string;
}

export type TranscriptEntryOriginV1 =
  | InboxWakeOriginV1
  | ConversationSummaryOriginV1;

export type AgentTranscriptEntryV1 =
  | {
      id: string;
      createdAtMs: number;
      kind: "message";
      role: "user" | "assistant";
      text: string;
      /** A provider transcript's references to what the person attached. */
      attachments?: ProviderTranscriptAttachmentV1[];
      /** What the entry is when neither the person nor the agent said it. */
      origin?: TranscriptEntryOriginV1;
      /** A person's message its agent received but has not taken up yet
       * (`waitingPrompts`); absent otherwise. */
      held?: true;
    }
  | {
      id: string;
      createdAtMs: number;
      kind:
        | "reasoning"
        | "tool_input"
        | "history_boundary"
        | "goal_continuation"
        | "pending_answer"
        | "session_exited";
      text: string;
    }
  | {
      id: string;
      /** 0 when the request names no time. */
      createdAtMs: number;
      /** What the agent waits for a person to answer now. */
      kind: "pending_request";
      /** `unknown` is a kind this reader doesn't know. */
      request: "permission" | "question" | "unknown";
      text: string;
    }
  | {
      id: string;
      createdAtMs: number;
      kind: "tool";
      name: string;
      state: "running" | "completed" | "failed" | "canceled";
      input: unknown;
      output: unknown;
    }
  | {
      id: string;
      createdAtMs: number;
      kind: "plan";
      value: unknown;
    }
  | {
      id: string;
      createdAtMs: number;
      /** Dure's local client lost contact with a Codex Cloud turn; the cloud
       * turn itself may still be running. */
      kind: "cloud_contact_lost";
      code: "cloud_client_lost";
      cause: string;
      resumable: boolean;
      followed: boolean;
      /** Outcome of Dure's automatic follow-up when `followed` is true; absent
       * while still pending or when not followed. */
      lostAnswer?: LostAnswer;
      text: string;
    }
  | {
      id: string;
      createdAtMs: number;
      kind: "error";
      code: string;
      text: string;
    };

export interface AgentTranscriptV1 {
  schemaVersion: 1;
  kind: "dure.agent_transcript";
  binding: AgentTranscriptBindingV1;
  scope: { kind: "all" } | { kind: "last"; count: number };
  entries: AgentTranscriptEntryV1[];
}

export function nativeAgentTranscriptSource(
  agent: unknown,
  runtimeBinding?: unknown,
): NativeAgentTranscriptSourceResolution;

export function recordedConversationId(agent: unknown): string | undefined;

export function recordedAgentTranscriptSource(
  agent: unknown,
): NativeAgentTranscriptSourceResolution;

export function collectAgentTranscript(input: {
  agentId: string;
  providerId: string;
  interactionSessionId: string;
  entryLimit: AgentTranscriptEntryLimit;
  readPage: (request: AgentTranscriptReadRequestV1) => Promise<unknown>;
}): Promise<AgentTranscriptV1>;

export function agentTranscriptFromProvider(input: {
  source: ProviderTranscriptSource;
  entryLimit: AgentTranscriptEntryLimit;
  transcript: ProviderConversationTranscriptV1;
}): AgentTranscriptV1;

export function formatAgentTranscript(
  transcript: AgentTranscriptV1,
  options?: { json?: boolean; backendId?: string },
): string;
