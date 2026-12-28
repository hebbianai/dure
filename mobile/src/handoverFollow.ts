import { handoverSession } from "./agentLoadWire";
import type { AgentChatTarget, HubProbeSession } from "./ipc";
import type { RemoteSession } from "./sessions";

export interface AgentLoadPort {
  readonly hubId: string;
  readonly target: AgentChatTarget;
  readonly fresh?: () => Promise<readonly HubProbeSession[]>;
  readonly terminal?: {
    readonly session: RemoteSession;
    readonly move: (next: HubProbeSession) => Promise<boolean>;
  };
}

/** A watch can close with the old terminal before it reports the restart.
 * Keep the old chat mounted until a fresh, unambiguous listing can replace it. */
export function createHandoverFollow(port: AgentLoadPort | undefined, refresh: () => void) {
  let generation = 0;
  let seeking: string | undefined;
  let arrived: string | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const stop = () => {
    ++generation;
    seeking = undefined;
    clearTimeout(timer);
  };
  function start(episode: string) {
    if (episode === arrived || episode === seeking || !port?.fresh) return;
    stop();
    const { fresh, terminal, target } = port;
    const current = generation;
    seeking = episode;
    async function look() {
      const rows = await fresh().catch(() => []);
      if (generation !== current) return;
      const next = handoverSession(rows, target);
      if (next?.agent_chat && !terminal) {
        stop();
        refresh();
        return;
      }
      if (terminal && next && !next.agent_chat &&
        (next.session_id !== terminal.session.session_id || next.terminal_epoch !== terminal.session.terminal_epoch)) {
        const moved = await terminal.move(next);
        if (generation !== current) return;
        if (moved) return stop();
      }
      timer = setTimeout(look, 1_000);
    }
    void look();
  }
  return {
    start, stop, episode: () => seeking,
    arrive(episode: string) {
      arrived = episode;
      if (seeking === arrived) stop();
    },
  };
}
