// Spaces 목록의 표시 상태 파생 — attention join(P0-1)의 순수 로직.
// 표시 상태 해석 자체는 attention watcher(agentAttentionWatch)가 소유한다;
// 여기는 그 결과를 목록 UI로 옮기는 랭크/정렬만 남는다.

import {
  type AgentDisplayState,
  attentionEquivalentState,
  PERSON_WAIT_EPISODES,
} from "@/lib/agents/agentStateModel";
export const SPACES_STATUS_RANK = {
  error: 0, blocked: 1, limit: 2, signedOut: 3, input: 4, working: 5,
  connecting: 6, waiting: 7, exited: 8, unknown: 9,
} satisfies Record<AgentDisplayState, number>;

type UnopenedAgentOrder = { unread: boolean; state: AgentDisplayState; name: string };

/** Whether the agent asks something of the person: a wait that stays open
 *  until they answer it, or a result nobody has read (#2056). */
function asksThePerson(agent: UnopenedAgentOrder): boolean {
  return agent.unread || PERSON_WAIT_EPISODES.has(attentionEquivalentState(agent.state));
}

/** 미오픈 에이전트 정렬 — what asks something of the person first, then the
 *  display state's rank (a wait above a result), then the name.
 *  열린 스페이스 행은 패널 순서를 유지한다(상태 변화로 행이 커서 밑에서
 *  튀지 않게) — 정렬은 '대기열' 성격인 미오픈 목록에만 적용한다. */
export function compareUnopenedAgents(a: UnopenedAgentOrder, b: UnopenedAgentOrder): number {
  if (asksThePerson(a) !== asksThePerson(b)) return asksThePerson(a) ? -1 : 1;
  if (SPACES_STATUS_RANK[a.state] !== SPACES_STATUS_RANK[b.state]) {
    return SPACES_STATUS_RANK[a.state] - SPACES_STATUS_RANK[b.state];
  }
  return a.name.localeCompare(b.name);
}

export interface RecentAgentActivity {
  text: string;
  at?: number;
}

/** Select one existing semantic activity without separating its text and time. */
export function latestAgentActivity(
  prompt?: RecentAgentActivity,
): RecentAgentActivity | undefined {
  return prompt;
}
