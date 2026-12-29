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
    readonly move: (next: HubProbeSession, current: () => boolean) => Promise<boolean>;
    readonly searchChanged?: () => void;
  };
}

/** A watch can close with the old terminal before it reports the restart.
 * Keep the old chat mounted until a fresh, unambiguous listing can replace it. */
export function createHandoverFollow(port: AgentLoadPort | undefined, refresh: () => void, expired: () => void) {
  let generation = 0;
  let seeking: string | undefined;
  let arrived: string | undefined;
  let paused = false;
  let reconnectAt = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let reconnect: ReturnType<typeof setTimeout> | undefined;
  const terminal = port?.terminal;

  function cancelTimers() {
    ++generation;
    clearTimeout(timer);
    clearTimeout(reconnect);
  }

  function stop() {
    if (!seeking) return;
    cancelTimers();
    seeking = undefined;
    document.removeEventListener("visibilitychange", lookWhileVisible);
    terminal?.searchChanged?.();
  }

  function lookWhileVisible() {
    cancelTimers();
    if (!seeking || paused || document.visibilityState === "hidden" || !port?.fresh) return;
    const { fresh, target } = port;
    const current = generation;
    let delay = 1_000;
    let missingSince: number | undefined;
    // Being offline cannot prove that the successor is missing. It can still
    // leave the person needing Reconnect, even if a listing never answers.
    const remaining = reconnectAt - Date.now();
    if (terminal && remaining > 0) reconnect = setTimeout(() => terminal.searchChanged?.(), remaining);
    terminal?.searchChanged?.();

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
      if (rows) missingSince ??= Date.now();
      else missingSince = undefined;
      if (terminal && next && !next.agent_chat &&
        (next.session_id !== terminal.session.session_id || next.terminal_epoch !== terminal.session.terminal_epoch)) {
        const moved = await terminal.move(next, () => generation === current).catch(() => false);
        if (generation !== current) return;
        if (moved) return stop();
      }
      if (missingSince !== undefined) {
        // A listed terminal that refused the attach is still a miss.
        const remaining = MISSING_MS - (Date.now() - missingSince);
        if (remaining <= 0) {
          stop();
          expired();
          return;
        }
        pause = Math.min(pause, remaining);
      }
      timer = setTimeout(look, pause);
      delay = Math.min(5_000, delay * 2);
    }
    void look();
  }

  return {
    start(episode: string) {
      if (episode === arrived || episode === seeking || !port?.fresh) return;
      stop();
      seeking = episode;
      reconnectAt = Date.now() + MISSING_MS;
      document.addEventListener("visibilitychange", lookWhileVisible);
      lookWhileVisible();
    },
    stop,
    episode: () => seeking,
    blocksReconnect: () => !!seeking && !paused && Date.now() < reconnectAt,
    pause() {
      paused = true;
      cancelTimers();
      if (seeking) terminal?.searchChanged?.();
    },
    resume() {
      paused = false;
      if (seeking) lookWhileVisible();
    },
    arrive(episode: string) {
      arrived = episode;
      if (seeking === arrived) stop();
    },
  };
}
