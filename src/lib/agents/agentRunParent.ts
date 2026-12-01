import { asRecord, hasOnlyKeys } from "@/lib/payloadGuards";

const SAFE_TOKEN = /^[A-Za-z0-9._:+-]{1,512}$/;

/** The Session a Run was started from — the spawn request's
 * `plan.request.parent`, the lead's Hmux Session when a lead starts workers
 * with `dure run` from a Dure pane. */
export interface AgentRunParentSessionV1 {
	readonly sessionId: string;
	readonly workspaceId: string;
}

/** The Agent a Run was started from when that agent has no terminal Session
 * of its own — the spawn request's `plan.request.parentAgent`, a Chat agent
 * that started workers with `dure run` from its tool shell. */
interface AgentRunParentAgentV1 {
	readonly agentId: string;
}

/** A Run's parent as a presentation request carries it: the exact Session
 * it was started from, or the Agent when it has none. */
export type AgentRunParentRefV1 = AgentRunParentSessionV1 | AgentRunParentAgentV1;

/** Client projection of a Run's parent. For a Session parent, `leadAgentId`
 * is the Agent the backend's Run registry recorded on the parent Session
 * (agentRunParentSync.ts), or, until it answers, the Agent that owned the
 * Session in this client when it first projected the Run. Either way the link
 * survives the lead's Session being replaced. An Agent parent names its lead
 * directly. */
export type AgentRunParentV1 =
	| (AgentRunParentSessionV1 & { readonly leadAgentId?: string })
	| AgentRunParentAgentV1;

function token(value: unknown): value is string {
	return typeof value === "string" && SAFE_TOKEN.test(value);
}

export function isAgentRunParentAgent(
	parent: AgentRunParentRefV1 | AgentRunParentV1,
): parent is AgentRunParentAgentV1 {
	return "agentId" in parent;
}

/** The wire and persisted shape of an Agent parent: exactly `{ agentId }`. */
export function parseAgentRunParentAgentV1(
	value: unknown,
): AgentRunParentAgentV1 | undefined {
	const candidate = asRecord(value);
	return candidate &&
		hasOnlyKeys(candidate, ["agentId"]) &&
		token(candidate.agentId)
		? { agentId: candidate.agentId }
		: undefined;
}

/** The wire shape the CLI sends: exactly the spawn receipt's parent. */
export function parseAgentRunParentSessionV1(
	value: unknown,
): AgentRunParentSessionV1 | undefined {
	const candidate = asRecord(value);
	return candidate &&
		hasOnlyKeys(candidate, ["sessionId", "workspaceId"]) &&
		token(candidate.sessionId) &&
		token(candidate.workspaceId)
		? { sessionId: candidate.sessionId, workspaceId: candidate.workspaceId }
		: undefined;
}

/** The persisted projection. Anything malformed is dropped, which only
 * ungroups the Agent; it never invalidates the Agent record. */
export function parseAgentRunParentV1(
	value: unknown,
): AgentRunParentV1 | undefined {
	const agent = parseAgentRunParentAgentV1(value);
	if (agent) return agent;
	const candidate = asRecord(value);
	if (
		!candidate ||
		!hasOnlyKeys(candidate, ["sessionId", "workspaceId", "leadAgentId"]) ||
		!token(candidate.sessionId) ||
		!token(candidate.workspaceId) ||
		(candidate.leadAgentId !== undefined && !token(candidate.leadAgentId))
	) {
		return undefined;
	}
	return {
		sessionId: candidate.sessionId,
		workspaceId: candidate.workspaceId,
		...(candidate.leadAgentId === undefined
			? {}
			: { leadAgentId: candidate.leadAgentId }),
	};
}

/** What lead resolution reads of an Agent. Structural, so `@/types` can name
 * `AgentRunParentV1` without this module depending back on it. */
export interface RunParentedAgent {
	readonly id: string;
	readonly runParent?: AgentRunParentV1;
	readonly runtimeBinding?: AgentRunParentSessionV1;
}

/** One key per parent Session or parent Agent, shared by everything that
 * groups a lead's workers. A Session key starts with its non-empty workspace
 * token, so an Agent key, which starts with the separator, never equals one. */
export function agentRunParentKey(parent: AgentRunParentRefV1): string {
	return isAgentRunParentAgent(parent)
		? `\u0000${parent.agentId}`
		: `${parent.workspaceId}\u0000${parent.sessionId}`;
}

/** How a Run parent names a lead: `session` is the Agent bound to the parent
 * Session now, `recorded` the Agent that owned it when this client first
 * projected the Run, `shell` a plain shell showing the Session, or whose pane
 * showed it before its Session was replaced, and `pane` the Agent a pane
 * that showed it became (a converted shell). The last two count only when no
 * Agent is bound to the Session. */
export type AgentRunLead<A, S = never> =
	| { readonly lead: A; readonly by: "session" | "recorded" | "pane" }
	| { readonly lead: S; readonly by: "shell" };

/** A plain shell that shows an Hmux Session: a lead below every Agent. */
export interface AgentRunShellHolder {
	readonly session: AgentRunParentSessionV1;
}

/** A Session a pane showed before the one it shows now, held by what that
 * pane is now: the shell it shows, or the Agent it became. */
export interface AgentRunPastSession<S> {
	readonly session: AgentRunParentSessionV1;
	readonly holder: { readonly shell: S } | { readonly agentId: string };
}

/** Index who holds each Session once; list each worker's leads against it,
 * most direct first. A lead is the one other Agent whose runtime binding is
 * the parent Session; the Agent recorded at first projection follows, so the
 * link survives the lead being rehosted; a shell showing the Session comes
 * last, or else what a pane that showed it before is now, and only when no
 * Agent is bound to it. A Session two other Agents claim names no Agent
 * lead: which of them started the worker is unknown. An Agent parent names
 * its manager directly, and the relation facts read it as it is
 * (agentRelationFacts.ts), so it lists no Session leads here. */
export function createAgentRunLeadsResolver<
	A extends RunParentedAgent,
	S extends AgentRunShellHolder = never,
>(
	agents: readonly A[],
	shells: readonly S[] = [],
	pastSessions: readonly AgentRunPastSession<S>[] = [],
): (
	agent: Pick<RunParentedAgent, "id" | "runParent">,
) => readonly AgentRunLead<A, S>[] {
	const holders = new Map<
		string,
		{ agents: A[]; shell?: S; past?: AgentRunPastSession<S>["holder"] }
	>();
	const holderOf = (session: AgentRunParentSessionV1) => {
		const key = agentRunParentKey(session);
		let holder = holders.get(key);
		if (!holder) {
			holder = { agents: [] };
			holders.set(key, holder);
		}
		return holder;
	};
	const byId = new Map<string, A>();
	for (const agent of agents) {
		byId.set(agent.id, agent);
		if (agent.runtimeBinding) holderOf(agent.runtimeBinding).agents.push(agent);
	}
	for (const shell of shells) holderOf(shell.session).shell ??= shell;
	for (const past of pastSessions) holderOf(past.session).past ??= past.holder;
	return (agent) => {
		const parent = agent.runParent;
		if (!parent || isAgentRunParentAgent(parent)) return [];
		const holder = holders.get(agentRunParentKey(parent));
		const owners = (holder?.agents ?? []).filter(
			(owner) => owner.id !== agent.id,
		);
		if (owners.length > 1) return [];
		const leads: AgentRunLead<A, S>[] = owners.map((lead) => ({
			lead,
			by: "session",
		}));
		const recorded =
			parent.leadAgentId === undefined
				? undefined
				: byId.get(parent.leadAgentId);
		if (recorded && recorded.id !== agent.id && recorded !== owners[0]) {
			leads.push({ lead: recorded, by: "recorded" });
		}
		// A Session an Agent is bound to stays that Agent's.
		if (!holder || holder.agents.length > 0) return leads;
		const successor = holder.shell ? { shell: holder.shell } : holder.past;
		if (successor && "shell" in successor) {
			leads.push({ lead: successor.shell, by: "shell" });
		} else if (successor) {
			const lead = byId.get(successor.agentId);
			if (lead && lead.id !== agent.id && lead !== recorded) {
				leads.push({ lead, by: "pane" });
			}
		}
		return leads;
	};
}

/** Each worker's most direct Session lead, or none. */
export function createAgentRunLeadResolver<A extends RunParentedAgent>(
	agents: readonly A[],
): (agent: Pick<RunParentedAgent, "id" | "runParent">) => A | undefined {
	const leadsOf = createAgentRunLeadsResolver(agents);
	return (agent) => leadsOf(agent)[0]?.lead;
}

/** The `runParent` to record once the backend's Run registry reported this
 * one for the Agent, or `undefined` when the Agent already records it. The
 * registry owns a Run's parent, so a missing parent is taken as reported. For
 * a parent Session it names the Agent its own journals recorded on that
 * Session, which replaces the lead this client recorded when it presented the
 * Run; a lead it can't name keeps the recorded one. */
export function reconciledAgentRunParent(
	current: AgentRunParentV1 | undefined,
	reported: AgentRunParentV1,
): AgentRunParentV1 | undefined {
	if (isAgentRunParentAgent(reported)) {
		return current &&
			isAgentRunParentAgent(current) &&
			current.agentId === reported.agentId
			? undefined
			: { agentId: reported.agentId };
	}
	const sameSession =
		current !== undefined &&
		!isAgentRunParentAgent(current) &&
		agentRunParentKey(current) === agentRunParentKey(reported);
	const leadAgentId =
		reported.leadAgentId ?? (sameSession ? current.leadAgentId : undefined);
	if (sameSession && current.leadAgentId === leadAgentId) return undefined;
	return {
		sessionId: reported.sessionId,
		workspaceId: reported.workspaceId,
		...(leadAgentId === undefined ? {} : { leadAgentId }),
	};
}

/** These Agents with the Run parents their backend reported reconciled in,
 * keyed by Agent id; the same array when every Agent already records its
 * parent. */
export function withReportedAgentRunParents<A extends RunParentedAgent>(
	agents: readonly A[],
	reported: ReadonlyMap<string, AgentRunParentV1>,
): readonly A[] {
	let changed = false;
	const next = agents.map((agent) => {
		const parent = reported.get(agent.id);
		const runParent =
			parent && reconciledAgentRunParent(agent.runParent, parent);
		if (!runParent) return agent;
		changed = true;
		return { ...agent, runParent };
	});
	return changed ? next : agents;
}

/** A presentation request's optional `parent`: absent stays absent, and
 * anything present must be exactly a parent Session or a parent Agent. */
export function parseRequestedAgentRunParent(
	value: unknown,
	refuse: (message: string) => never,
): AgentRunParentRefV1 | undefined {
	if (value === undefined) return undefined;
	return (
		parseAgentRunParentSessionV1(value) ??
		parseAgentRunParentAgentV1(value) ??
		refuse("parent is invalid")
	);
}

/** The `runParent` of an Agent a Run presents, to spread into it. A parent
 * already recorded stays, so the lead it names survives a later rehost; an
 * Agent parent is recorded as it is; a requested Session is recorded with the
 * Agent that owns it in this client now. */
export function presentedAgentRunParent(
	agent: Pick<RunParentedAgent, "id" | "runParent">,
	parent: AgentRunParentRefV1 | undefined,
	agents: readonly RunParentedAgent[],
): { runParent?: AgentRunParentV1 } {
	if (agent.runParent) return { runParent: agent.runParent };
	if (!parent) return {};
	if (isAgentRunParentAgent(parent)) return { runParent: { agentId: parent.agentId } };
	const lead = createAgentRunLeadResolver(agents)({
		id: agent.id,
		runParent: parent,
	});
	return {
		runParent: lead ? { ...parent, leadAgentId: lead.id } : { ...parent },
	};
}
