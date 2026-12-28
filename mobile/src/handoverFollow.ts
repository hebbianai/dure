import { handoverSession } from "./agentLoadWire";
import type { AgentChatTarget, HubProbeSession } from "./ipc";
import type { RemoteSession } from "./sessions";

const MISSING_MS = 120_000;

export interface AgentLoadPort {
  readonly hubId: string;
  readonly target: AgentChatTarget;
  /** Undefined means the hub did not answer. An empty list is an answer. */
  readonly fresh?: () => Promise<readonly HubProbeSession[] | undefined>;
  readonly terminal?: {
    readonly session: Pick<RemoteSession, "session_id" | "terminal_epoch">;
    readonly move: (next: HubProbeSession) => Promise<boolean>;
    readonly searchChanged?: () => void;
  };
}

/** A watch can close with the old terminal before it reports the restart.
 * Keep the old chat mounted until a fresh, unambiguous listing can replace it. */
export function createHandoverFollow(port: AgentLoadPort | undefined, refresh: () => void, expired: () => void) {
  let generation = 0;
  let seeking: string | undefined;
  let arrived: string | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const stop = () => {
    if (!seeking) return;
    ++generation;
    seeking = undefined;
    clearTimeout(timer);
    port?.terminal?.searchChanged?.();
  };
  function start(episode: string) {
    if (episode === arrived || episode === seeking || !port?.fresh) return;
    stop();
    const { fresh, terminal, target } = port;
    const current = generation;
    seeking = episode;
    terminal?.searchChanged?.();
    let delay = 1_000;
    let missingSince: number | undefined;
    async function look() {
      const rows = await fresh().catch(() => undefined);
      if (generation !== current) return;
      const next = rows && handoverSession(rows, target);
      let pause = delay;
      if (next?.agent_chat && !terminal) {
        stop();
        refresh();
        return;
      }
      if (terminal && next && !next.agent_chat &&
        (next.session_id !== terminal.session.session_id || next.terminal_epoch !== terminal.session.terminal_epoch)) {
        missingSince = undefined;
        const moved = await terminal.move(next);
        if (generation !== current) return;
        if (moved) return stop();
      } else if (!rows) {
        // Time offline cannot establish consecutive listings without a successor.
        missingSince = undefined;
      } else {
        const now = Date.now();
        missingSince ??= now;
        const remaining = MISSING_MS - (now - missingSince);
        if (remaining <= 0) {
          stop();
          expired();
          return;
        }
        // Confirm absence at the deadline, even between two regular polls.
        pause = Math.min(pause, remaining);
      }
      timer = setTimeout(look, pause);
      delay = Math.min(5_000, delay * 2);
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
