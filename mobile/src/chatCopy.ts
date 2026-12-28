/**
 * What the chat says about its states, in the person's language: why it
 * waits or falls back to the terminal, what the agent raised, and the
 * composer's one line of feedback (a problem with the prompt or a picture,
 * or why a prompt came back).
 */

import { parseTurnFailureReason, presentTurnFailure } from "@/lib/agents/chat/turnFailureReason";
import { AGENT_STATUS_MARK } from "@/lib/agents/agentStatusMark";
import type { AttentionNotice, ChatFallback, ChatWait } from "./chat";
import { compactDurationIn } from "@/lib/ui/compactDuration";
import type { PromptProblem, Returned } from "./chatQueue";
import type { ComposerProblem } from "./composerPictures";
import { currentLanguage, t } from "./i18n";
import { MAX_PROMPT_PICTURES } from "./promptPictures";

export type ComposerNote =
  | { readonly kind: "problem"; readonly problem: PromptProblem }
  | { readonly kind: "picture"; readonly problem: ComposerProblem }
  | ({ readonly kind: "returned" } & Returned);

export const WAIT_TEXT: Record<ChatWait, string> = {
  conversation_unknown: "chat.wait.conversationUnknown",
  transcript_unavailable: "chat.wait.transcriptUnavailable",
  probe_timeout: "chat.wait.unreachable",
  unavailable: "chat.wait.unreachable",
  unreachable: "chat.wait.unreachable",
  no_answer: "chat.wait.noAnswer",
  session_not_found: "chat.wait.sessionNotFound",
  unknown: "chat.wait.unknown",
};

/** The fallback's one line, also shown by the caller as it switches to Terminal. */
export const FALLBACK_TEXT: Record<ChatFallback, string> = {
  update_phone: "chat.fallback.updatePhone",
  update_server: "chat.fallback.updateServer",
  not_available: "chat.fallback.notAvailable",
};

/** Past the computer's picture limit: about how long until pictures may go
 * again, in whole minutes rounded up, and nothing of it once they may. */
function rateLimitedText(retryAtMs: number | undefined, nowMs: number): string {
  if (retryAtMs === undefined || retryAtMs <= nowMs) return t("chat.returned.rateLimited");
  const minutes = Math.ceil((retryAtMs - nowMs) / 60_000);
  return t("chat.returned.rateLimitedFor", { wait: compactDurationIn(currentLanguage(), [[minutes, "minute"]]) });
}

function returnedText({ reason, retryAtMs }: Returned, nowMs: number): string {
  switch (reason) {
    case "identity_changed":
      return t("chat.returned.identityChanged");
    case "input_draft_pending":
      return t("chat.returned.inputDraftPending");
    case "uncertain":
      return t("chat.returned.uncertain");
    case "unsupported_runtime":
    case "remote_unsupported":
      return t("chat.fallback.notAvailable");
    case "unavailable":
    case "session_not_found":
      return t("chat.returned.unavailable");
    case "conversation_unknown":
      return t("chat.returned.conversationUnknown");
    case "invalid_request":
      return t("chat.returned.invalid");
    case "rate_limited":
      return rateLimitedText(retryAtMs, nowMs);
    case "pictures_lost":
      return t("chat.returned.picturesLost");
    case "uncertain_pictures_lost":
      return t("chat.returned.uncertainPicturesLost");
    default:
      return t("chat.returned.notSent");
  }
}

/** Why a picture was not added to the composer. */
export function composerProblemText(problem: ComposerProblem): string {
  switch (problem) {
    case "type":
      return t("chat.pictures.problem.type");
    case "size":
      return t("chat.pictures.problem.size");
    case "count":
      return t("chat.problem.pictures", { limit: MAX_PROMPT_PICTURES });
    case "unreadable":
      return t("chat.pictures.problem.unreadable");
    case "unavailable":
      return t("chat.pictures.unavailable");
    case "empty":
      return t("chat.files.problem.empty");
    case "large":
      return t("chat.files.problem.large");
    case "many":
      return t("chat.files.problem.many");
  }
}

export function noteText(note: ComposerNote | undefined, nowMs = Date.now()): string {
  if (!note) return "";
  switch (note.kind) {
    case "problem":
      return problemText(note.problem);
    case "picture":
      return composerProblemText(note.problem);
    case "returned":
      return returnedText(note, nowMs);
  }
}

/** The line above the composer for what the agent raised in its terminal. */
export function attentionNoticeText(notice: AttentionNotice, turnFailure?: string): string {
  const reason = parseTurnFailureReason(turnFailure);
  if (reason && (notice.kind === "error" || notice.kind === "limit")) return t(presentTurnFailure(reason).copy);
  switch (notice.kind) {
    case "error":
      return t("agents.chat.lifecycle.turn_failed");
    case "limit":
      return t(AGENT_STATUS_MARK.limit.labelKey);
    case "held_prompts":
      return notice.count === 1
        ? t("chat.attention.heldPrompts.one")
        : t("chat.attention.heldPrompts.other", { n: notice.count });
    case "dialog":
      return t("chat.attention.dialog");
    case "code_mode":
      return t("chat.attention.codeMode");
    case "start_held":
      return t("chat.attention.startHeld");
    case "asking":
      return t("chat.attention.asking");
  }
}

function problemText(problem: PromptProblem): string {
  switch (problem.kind) {
    case "empty":
      return "";
    case "control":
      return t("chat.problem.control");
    case "too_long":
      return t("chat.problem.tooLong", { bytes: problem.bytes, limit: problem.limit });
    case "pictures":
      return t("chat.problem.pictures", { limit: problem.limit });
  }
}
