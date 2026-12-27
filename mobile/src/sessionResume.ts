import { newActionId } from "./actionId";
import { invoke } from "./invokeCommand";
import type { RemoteSession } from "./sessions";
import type { TalkAskApp } from "./talkAsk";

type ResumeAnswer =
  | { outcome: "resumed" | "already_resumed"; session_id: string }
  | { outcome: "removed" | "refused" | "failed" };

export interface ResumeNavigation {
  trackScreen(): () => boolean;
  refresh(): Promise<void>;
  leave(): void;
}

/** Keep the press across a lost answer. Never attach using the ended generation. */
export function resumeAction(
  { id, boxId }: { id: string; boxId: string },
  session: RemoteSession,
  agentId: string,
  navigation: ResumeNavigation,
  asks: TalkAskApp,
) {
  let press: string | undefined;
  return async () => {
    const here = navigation.trackScreen();
    press ??= newActionId();
    const answer = await invoke<ResumeAnswer>("hub_resume_session", {
      id,
      input: {
        box_id: boxId, workspace_id: session.workspace_id, session_id: session.session_id,
        terminal_epoch: session.terminal_epoch, agent_id: agentId, action_id: press,
      },
    });
    if (answer.outcome === "failed" || answer.outcome === "refused") {
      press = undefined;
      throw new Error("resume failed");
    }
    await navigation.refresh();
    if (!here()) return;
    if (answer.outcome === "removed") return navigation.leave();
    const hub = asks.listing().hubs.find((row) => row.hubId === id && row.reachable);
    const current = hub && "session_id" in answer && hub.sessions.find((row) =>
      row.box_id === boxId && row.session_id === answer.session_id && !row.agent_chat);
    if (!hub || !current) throw new Error("resumed session unavailable");
    asks.open({ kind: "hub", hubId: id, hubLabel: hub.hubLabel, reachable: true, session: current });
  };
}
