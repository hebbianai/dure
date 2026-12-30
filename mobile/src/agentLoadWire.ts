/** Optional on both chat watches. A new watch starts with no previous reading. */
import type { HubProbeSession } from "./ipc";
import { newActionId } from "./actionId";
import { invoke } from "./invokeCommand";

interface LongLine {
  readonly episode: string;
  readonly held_up_seconds: number;
}

interface Handover {
  readonly episode: string;
  readonly state: "waiting" | "writing" | "starting" | "failed" | "uncertain" | "compacting";
  readonly reason?: string;
  readonly compact?: boolean;
}

export interface AgentLoad {
  readonly hand_off?: { name: string; work: string; workers?: number };
  readonly line?: LongLine;
  readonly can_handover: boolean;
  readonly can_compact: boolean;
  readonly handover?: Handover;
}

export interface AgentLoadNotice {
  readonly agent_load_v1: boolean;
  readonly agent_load?: AgentLoad | null;
}

function object(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

function episode(value: unknown): value is string {
  return typeof value === "string" && value.length > 0;
}

function longLine(value: unknown): value is LongLine {
  return object(value) && episode(value.episode) && typeof value.held_up_seconds === "number"
    && Number.isSafeInteger(value.held_up_seconds) && value.held_up_seconds >= 0;
}

function handover(value: unknown): value is Handover {
  return object(value) && episode(value.episode) && typeof value.state === "string"
    && ["waiting", "writing", "starting", "failed", "uncertain", "compacting"].includes(value.state)
    && (value.reason === undefined || typeof value.reason === "string")
    && (value.compact === undefined || typeof value.compact === "boolean");
}

export function readAgentLoad(event: unknown, previous?: AgentLoad): AgentLoad | undefined {
  if (!object(event) || !("agent_load" in event)) return previous;
  const load = event.agent_load;
  if (!object(load)) return undefined;
  const { line, can_handover, can_compact, handover: status } = load;
  if (typeof can_handover !== "boolean" || typeof can_compact !== "boolean") return undefined;
  const hand = load.hand_off;
  const handed = object(hand) && typeof hand.name === "string" && typeof hand.work === "string" &&
    hand.name.trim() && hand.work.trim() && !/[\r\n]/.test(hand.name + hand.work)
    ? { name: hand.name, work: hand.work,
      ...(typeof hand.workers === "number" && Number.isInteger(hand.workers) && hand.workers > 0 && hand.workers <= 32
        ? { workers: hand.workers } : {}) } : undefined;
  if (!longLine(line) && !handover(status) && !handed) return undefined;
  return {
    can_handover, can_compact,
    ...(handed ? { hand_off: handed } : {}),
    ...(longLine(line) ? { line } : {}),
    ...(handover(status) ? { handover: status } : {}),
  };
}

type ContextRequest =
  | { readonly action: "handover" | "compact"; readonly action_id: string }
  | { readonly action: "cancel" | "resend" | "dismiss"; readonly episode: string };

export interface ContextResult {
  readonly outcome: "accepted" | "stale" | "busy" | "refused" | "unknown";
}

/** Keep this request for a retry when its answer is lost. */
export function newContextPress(action: "handover" | "compact") {
  return { action, action_id: newActionId() };
}

export function contextRequest(action: ContextRequest["action"], key: string): ContextRequest {
  return action === "handover" || action === "compact" ? { action, action_id: key } : { action, episode: key };
}

export function sendContextRequest(
  offered: boolean,
  hubId: string,
  target: { boxId: string; agentId: string },
  request: ContextRequest,
): Promise<ContextResult> | undefined {
  if (!offered) return undefined;
  return invoke<ContextResult>("hub_agent_context", { id: hubId, input: { ...target, request } });
}

/** A Chat already has a queued receipt. A terminal has no PTY record for held text. */
export function waitsForHandover(answer: { state: string; delivery?: string | null }): boolean {
  return answer.state === "waiting" || (answer.state === "done" && answer.delivery === "queued");
}

type Listed = Pick<HubProbeSession, "session_id" | "box_id" | "ready" | "conversation" | "agent_chat"> & {
  presentation?: { agentId?: string } | null;
};

/** After a restart, look in this hub's fresh catalog. An absent or
 * transitional listing cannot prove that an open agent's chat ended. */
export function handoverSession<T extends Listed>(
  rows: readonly T[],
  target: { boxId: string; agentId: string },
): T | undefined {
  const matches = rows.filter(row => row.ready && row.box_id === target.boxId &&
    (row.agent_chat ? row.session_id === target.agentId : row.conversation && row.presentation?.agentId === target.agentId));
  return matches.length === 1 ? matches[0] : undefined;
}
