import { newActionId } from "./actionId";
import { t } from "./i18n";
import { invoke } from "./invokeCommand";
import type { RemoteSession } from "./sessions";
import type { TalkAskApp } from "./talkAsk";

export interface EndedSessionOffers {
  /** The Host ended, and the computer reads the agent's last conversation, read only (#844): the row opens on it. */
  last_conversation?: boolean;
  /** This computer offers Resume for this exact terminal generation. */
  resume_session?: boolean;
}

type ResumeAnswer =
  | { outcome: "resumed" | "already_resumed"; session_id: string }
  | { outcome: "removed" }
  | { outcome: "refused" }
  | { outcome: "failed"; reason?: string };

export type ResumeProblem = "refused" | "failed" | "account_unavailable" | "folder_gone";

export function resumeProblemText(problem: ResumeProblem): string {
  if (problem === "refused") return t("terminal.recovery.resumeRefused");
  if (problem === "account_unavailable") {
    return t("agents.runtime.keptLogin.check", { check: t("terminal.recovery.checkOnComputer") });
  }
  return t(problem === "folder_gone" ? "agents.startFailure.folderGone" : "terminal.recovery.resumeFailed");
}

function failedProblem(reason?: string): ResumeProblem {
  return reason === "account_unavailable" || reason === "folder_gone" ? reason : "failed";
}

function invokeResume(
  { id, boxId }: { id: string; boxId: string },
  session: RemoteSession,
  agentId: string,
  actionId: string,
): Promise<ResumeAnswer> {
  return invoke<ResumeAnswer>("hub_resume_session", {
    id,
    input: {
      box_id: boxId,
      workspace_id: session.workspace_id,
      session_id: session.session_id,
      terminal_epoch: session.terminal_epoch,
      agent_id: agentId,
      action_id: actionId,
    },
  });
}

/** Resumes an ended terminal generation without navigating away from the
 * current screen (used by unfinished "Go on" before posting the prompt).
 * Callers keep `actionId` when `lost` is true and mint a fresh one after a
 * definite `failed` or `refused` answer. */
export async function resumeSessionOnly(
  target: { id: string; boxId: string },
  session: RemoteSession,
  agentId: string,
  actionId: string = newActionId(),
): Promise<
  | { readonly outcome: "resumed" | "removed" }
  | { readonly problem: ResumeProblem; readonly lost?: true }
> {
  let answer: ResumeAnswer;
  try {
    answer = await invokeResume(target, session, agentId, actionId);
  } catch {
    return { problem: "failed", lost: true };
  }
  if (answer.outcome === "refused") return { problem: "refused" };
  if (answer.outcome === "failed") return { problem: failedProblem(answer.reason) };
  if (answer.outcome === "removed") return { outcome: "removed" };
  return { outcome: "resumed" };
}

export interface ResumeNavigation {
  trackScreen(): () => boolean;
  refresh(): Promise<void>;
  leave(): void;
}

/** Keep the press across a lost answer. Never attach using the ended generation. */
export function resumeAction(
  target: { id: string; boxId: string },
  session: RemoteSession,
  agentId: string,
  navigation: ResumeNavigation,
  asks: TalkAskApp,
) {
  let press: string | undefined;
  return async (): Promise<ResumeProblem | undefined> => {
    const here = navigation.trackScreen();
    press ??= newActionId();
    const answer = await invokeResume(target, session, agentId, press);
    if (answer.outcome === "refused") {
      // The answer is final even if refreshing the list fails.
      void navigation.refresh().catch(() => {});
      return "refused";
    }
    if (answer.outcome === "failed") {
      press = undefined;
      return failedProblem(answer.reason);
    }
    // A completed start can reach the phone before its catalog row does.
    for (let read = 0; read < 2; read++) {
      if (!here()) return;
      await navigation.refresh();
      if (!here()) return;
      if (answer.outcome === "removed") {
        navigation.leave();
        return;
      }
      const hub = asks.listing().hubs.find((row) => row.hubId === target.id && row.reachable);
      const current = hub?.sessions.find((row) =>
        row.box_id === target.boxId && row.session_id === answer.session_id && !row.agent_chat);
      if (hub && current) {
        asks.open({ kind: "hub", hubId: target.id, hubLabel: hub.hubLabel, reachable: true, session: current });
        return;
      }
    }
    throw new Error("resumed session unavailable");
  };
}
