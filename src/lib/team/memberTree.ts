// A conversation's members as its member list shows them: people, then
// agents as a tree under their managers (#1286 design v2, 9.1 and 9.8).
import type {
	ConversationKey,
	OrganizationId,
	PrincipalId,
	TeamAgent,
	TeamAgentLiveState,
	TeamChannelsSnapshot,
	TeamPerson,
} from "@/lib/team/teamModel";

export interface AgentNode {
	agent: TeamAgent;
	children: AgentNode[];
	/** A manager link that crosses owners: it carries no authority, so the
	 * agent stands as a root and the list says where the link points. */
	outsideManager?: PrincipalId;
}

export interface MemberTree {
	people: TeamPerson[];
	agents: AgentNode[];
}

const byName = (a: { name: string }, b: { name: string }) =>
	a.name.localeCompare(b.name);

export function memberTree(
	snapshot: Pick<TeamChannelsSnapshot, "directory" | "viewer">,
	members: readonly PrincipalId[],
): MemberTree {
	const people: TeamPerson[] = [];
	const agents = new Map<PrincipalId, TeamAgent>();
	for (const id of new Set(members)) {
		const principal = snapshot.directory.get(id);
		if (principal?.kind === "person") people.push(principal);
		else if (principal?.kind === "agent") agents.set(id, principal);
	}
	people.sort((a, b) =>
		a.id === snapshot.viewer ? -1 : b.id === snapshot.viewer ? 1 : byName(a, b),
	);

	const nodes = new Map<PrincipalId, AgentNode>();
	for (const [id, agent] of agents) nodes.set(id, { agent, children: [] });
	const roots: AgentNode[] = [];
	for (const node of nodes.values()) {
		const { manager, owner } = node.agent;
		const managerNode = manager === undefined ? undefined : nodes.get(manager);
		const managerAgent =
			manager === undefined ? undefined : snapshot.directory.get(manager);
		if (managerAgent?.kind === "agent" && managerAgent.owner !== owner) {
			node.outsideManager = manager;
			roots.push(node);
		} else if (managerNode && !closesCycle(node, managerNode, nodes)) {
			managerNode.children.push(node);
		} else {
			roots.push(node);
		}
	}
	const sortTree = (list: AgentNode[]) => {
		list.sort((a, b) => byName(a.agent, b.agent));
		for (const node of list) sortTree(node.children);
	};
	sortTree(roots);
	// The viewer's own agents first, then each owner's in name order.
	const ownerName = (node: AgentNode) =>
		snapshot.directory.get(node.agent.owner)?.name ?? node.agent.owner;
	roots.sort((a, b) => {
		const mine =
			Number(b.agent.owner === snapshot.viewer) -
			Number(a.agent.owner === snapshot.viewer);
		return mine || ownerName(a).localeCompare(ownerName(b));
	});
	return { people, agents: roots };
}

/** How many of a conversation's members its list shows, and whether it
 * has more than it shows: the host has more to list than was read, or
 * lists someone this app can't name. Undefined while that says nothing:
 * the members are not read yet, or none of them can be named, as before
 * the people are read. */
export function membersShown(
	snapshot: Pick<TeamChannelsSnapshot, "directory" | "members" | "moreMembers">,
	conversation: ConversationKey,
): { count: number; more: boolean } | undefined {
	const members = snapshot.members.get(conversation);
	if (!members) return undefined;
	const ids = new Set(members);
	const count = [...ids].filter((id) => snapshot.directory.has(id)).length;
	const more = count < ids.size || (snapshot.moreMembers?.has(conversation) ?? false);
	return count === 0 && more ? undefined : { count, more };
}

/** What a conversation's member list leaves out: a further page the host
 * has, or else someone this app can't name. Nothing until the
 * organization's people are read, when it can name nobody yet. */
export function membersLeftOut(
	snapshot: Pick<TeamChannelsSnapshot, "directory" | "members" | "moreMembers" | "organizationMembers">,
	organization: OrganizationId,
	conversation: ConversationKey,
): "page" | "unnamed" | undefined {
	if (!snapshot.organizationMembers.get(organization)?.length) return undefined;
	if (snapshot.moreMembers?.has(conversation)) return "page";
	const members = snapshot.members.get(conversation) ?? [];
	return members.some((id) => !snapshot.directory.has(id)) ? "unnamed" : undefined;
}

/** Whether hanging `node` under `manager` would make the tree a ring. */
function closesCycle(
	node: AgentNode,
	manager: AgentNode,
	nodes: ReadonlyMap<PrincipalId, AgentNode>,
): boolean {
	const seen = new Set<PrincipalId>([node.agent.id]);
	let current: AgentNode | undefined = manager;
	while (current) {
		if (seen.has(current.agent.id)) return true;
		seen.add(current.agent.id);
		const next: PrincipalId | undefined = current.agent.manager;
		current = next === undefined ? undefined : nodes.get(next);
	}
	return false;
}

/** The order live states are counted in, most needing a person first. */
const STATE_ORDER: readonly TeamAgentLiveState[] = [
	"needs_owner",
	"working",
	"waiting",
	"offline",
];

/** How many agents under `node` are in each state: what a folded subtree
 * says instead of its rows (states only, #1240). */
export function subtreeStates(
	node: AgentNode,
): { state: TeamAgentLiveState; count: number }[] {
	const counts = new Map<TeamAgentLiveState, number>();
	const visit = (each: AgentNode) => {
		for (const child of each.children) {
			const state = child.agent.state ?? "offline";
			counts.set(state, (counts.get(state) ?? 0) + 1);
			visit(child);
		}
	};
	visit(node);
	return STATE_ORDER.flatMap((state) => {
		const count = counts.get(state);
		return count ? [{ state, count }] : [];
	});
}
