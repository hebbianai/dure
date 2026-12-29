/** Notification actions and the channel that opens their agent. */
import { Channel } from "@tauri-apps/api/core";
import { invoke } from "./invokeCommand";
import type { AgentChatAction, AgentChatTarget } from "./ipc";
import type { AlertActions, PushActivation } from "./pushActivation";

type CheckedAnswer = AgentChatTarget & Extract<AgentChatAction, { kind: "answer" }>;

/** The paired detail the person can see, using the same keys as a tap. */
export type PushView = { hub: string; session: string } | { hub: string; conversation: string };

export const pushCommands = {
  pushView: (view: PushView | null) => invoke<void>("push_view", { view }),
  /** Register the actions and mirror the owner's settings and copy for background presses. */
  pushAlertActions: (actions: AlertActions) => invoke<void>("push_alert_actions", { actions }),
  /** Read only. A missing permission returns null and an unreadable page rejects. */
  prepareChatAlert: (hub: string, session: string, press: NonNullable<PushActivation["chatAnswer"]>) =>
    invoke<CheckedAnswer | null>("prepare_chat_alert", { hub, session, press }),
  /** A launch tap waits for this listener. A later listener replaces it. */
  pushActivations: async (onActivation: (activation: PushActivation) => void): Promise<void> => {
    const channel = new Channel<PushActivation>();
    channel.onmessage = onActivation;
    await invoke<void>("push_activations", { channel });
  },
};
