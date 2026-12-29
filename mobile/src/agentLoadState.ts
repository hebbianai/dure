/** The hub owns progress. The phone owns only a question and the receipt of a press. */
import { type AgentLoad, type AgentLoadNotice, type ContextResult, contextRequest, readAgentLoad } from "./agentLoadWire";

type Request = ReturnType<typeof contextRequest>;
type Start = "handover" | "compact";
type Press = { episode: string; request: Request };
type Problem = Exclude<ContextResult["outcome"], "accepted"> | "lost";

export interface LoadState {
  readonly offered?: boolean;
  readonly load?: AgentLoad;
  readonly question?: Start;
  readonly sending?: Press;
  readonly retry?: Press;
  readonly problem?: Problem;
}

function episode(load?: AgentLoad) {
  return load?.handover?.episode ?? load?.line?.episode;
}

export function receiveLoad(state: LoadState, notice: AgentLoadNotice): LoadState {
  const offered = notice.agent_load_v1 === true;
  const load = offered ? readAgentLoad(notice, state.load) : undefined;
  const same = load && episode(load) === episode(state.load) && load.handover?.state === state.load?.handover?.state;
  if (!same) return { offered, load, sending: state.sending };
  const allowed = state.question === "handover" ? load.can_handover : load.can_compact || load.handover?.compact;
  return { ...state, offered, load, question: allowed ? state.question : undefined };
}

export function loadDisplay({ load }: LoadState, pending: boolean, keyboard: boolean) {
  if (load?.handover) return { kind: load.handover.state, ...load.handover };
  if (!load?.line || pending || keyboard || !(load.can_handover || load.can_compact)) return;
  return { kind: "offer" as const, ...load.line, fresh: load.can_handover, compact: load.can_compact };
}

export function handingOver(load?: AgentLoad): boolean {
  const job = load?.handover;
  return !!job && !job.compact && ["waiting", "writing", "starting"].includes(job.state);
}

export type LoadChoice = "ask" | "summary" | "close" | "confirm" | "retry" | "cancel" | "resend" | "dismiss";

export function chooseLoad(state: LoadState, choice: LoadChoice, newPress: (action: Start) => Request): LoadState {
  const row = loadDisplay(state, false, false);
  if (!row || state.sending) return state;
  if (choice === "close") return { ...state, question: undefined };
  if (choice === "ask" && row.kind === "offer") return { ...state, question: row.fresh ? "handover" : "compact" };
  if (choice === "summary" && row.compact) return { ...state, question: "compact" };
  let request: Request;
  if (choice === "confirm" && state.question) {
    request = state.retry?.request.action === state.question ? state.retry.request : newPress(state.question);
  } else if (choice === "retry" && row.kind === "failed" && !row.compact) {
    request = state.retry?.request.action === "handover" ? state.retry.request : newPress("handover");
  } else if (
    (choice === "cancel" && row.kind === "waiting") ||
    (choice === "resend" && row.kind === "uncertain") ||
    (choice === "dismiss" && ["offer", "failed", "uncertain"].includes(row.kind))
  ) {
    request = contextRequest(choice, row.episode);
  } else return state;
  return { offered: state.offered, load: state.load, sending: { episode: row.episode, request } };
}

export function finishLoad(state: LoadState, press: Press, outcome: ContextResult["outcome"] | "lost"): LoadState {
  if (state.sending !== press) return state;
  if (episode(state.load) !== press.episode || outcome === "accepted") return { ...state, sending: undefined };
  const retry = (outcome === "lost" || outcome === "unknown") && "action_id" in press.request ? press : undefined;
  return { ...state, sending: undefined, problem: outcome, retry };
}
