// Plain shells as nodes of the relation forest. `dure run` started in a
// plain shell pane records that pane's Hmux Session as the Run's parent
// (cli/lib/run-parent.mjs). The shell has no Agent record, so the node is the
// Session itself; the panes that show it are its attributes, so moving or
// reattaching a pane keeps the node, and two panes showing one Session are
// one node. Rehost, the managed shell upgrade, recovery and conversion give
// a pane a new Session and record the old one on the pane
// (paneBindingLineage.ts). Each such past Session is held by what its pane is
// now — the shell it shows, or the Agent a converted shell became — so a Run
// started before the pane's Session was replaced keeps its lead. The panes
// are the ones the Spaces list interprets (spacesPaneProjection), read from
// the saved layouts, so every reader of the forest sees the same shells. The
// module imports no React.
import type {
	AgentRunParentSessionV1,
	AgentRunPastSession,
} from "@/lib/agents/agentRunParent";
import { hmuxSessionMetadataKey } from "@/lib/hmux/identity/hmuxSessionMetadata";
import {
	createSpacesPaneProjection,
	type SpacePane,
} from "@/lib/spaces/spacesPaneProjection";
import type { AppState } from "@/store";

const SHELL_NODE_KEY_PREFIX = "shell:";

/** The key of the shell node for an Hmux Session, in the relation forest
 * and in every list that shows the shell. It is printable, so it can stand
 * in a DOM attribute and a CSS selector. */
export function shellNodeKey(session: AgentRunParentSessionV1): string {
	return `${SHELL_NODE_KEY_PREFIX}${hmuxSessionMetadataKey(session.workspaceId, session.sessionId)}`;
}

/** Whether a relation or list key names a shell node, not an Agent. */
export function isShellNodeKey(key: string): boolean {
	return key.startsWith(SHELL_NODE_KEY_PREFIX);
}

/** A plain shell pane: a terminal or SSH pane with no Agent. */
type ShellPane = SpacePane & { readonly kind: "term" | "ssh" };

/** An Hmux Session plain shell panes show. */
export interface ShellRelationNode {
	/** `shellNodeKey(session)`. */
	readonly key: string;
	/** The parent `dure run` records when it is started in one of its panes. */
	readonly session: AgentRunParentSessionV1;
	/** The panes that show it, in Space and layout order; never empty. */
	readonly panes: readonly ShellPane[];
}

/** A Session a pane showed before, held by the shell node or the Agent that
 * pane is now. */
export type PastSession = AgentRunPastSession<ShellRelationNode>;

/** Every shell node, each by its key, and the past Sessions of every pane. */
export interface ShellRelationNodeIndex {
	/** In the order their first pane comes in. */
	readonly nodes: readonly ShellRelationNode[];
	readonly byKey: ReadonlyMap<string, ShellRelationNode>;
	/** Oldest first, in pane order. Only a Session no shell pane shows now,
	 * which the panes of one node alone showed: of two, which started its
	 * Runs is unknown. */
	readonly pastSessions: readonly PastSession[];
}

/** No shells and no past Sessions. */
export const NO_SHELL_RELATION_NODES: ShellRelationNodeIndex = {
	nodes: [],
	byKey: new Map(),
	pastSessions: [],
};

/** The relation node that holds a past Session: a shell key or an Agent id. */
export function pastSessionHolderKey(holder: PastSession["holder"]): string {
	return "shell" in holder ? holder.shell.key : holder.agentId;
}

function isShellPane(pane: SpacePane): pane is ShellPane {
	return pane.kind !== "agent";
}

function shellRelationNodeIndex(
	panes: readonly SpacePane[],
): ShellRelationNodeIndex {
	const shells = new Map<
		string,
		{ session: AgentRunParentSessionV1; panes: ShellPane[] }
	>();
	for (const pane of panes) {
		if (!isShellPane(pane) || !pane.hmuxIdentity) continue;
		const session = {
			sessionId: pane.hmuxIdentity.sessionId,
			workspaceId: pane.hmuxIdentity.workspaceId,
		};
		const key = shellNodeKey(session);
		const shell = shells.get(key);
		if (shell) shell.panes.push(pane);
		else shells.set(key, { session, panes: [pane] });
	}
	const byKey = new Map<string, ShellRelationNode>();
	for (const [key, shell] of shells) byKey.set(key, { key, ...shell });
	return {
		nodes: [...byKey.values()],
		byKey,
		pastSessions: pastSessionsOf(panes, byKey),
	};
}

/** What each pane is now, as the holder of the Sessions it showed before. */
function paneHolder(
	pane: SpacePane,
	shells: ReadonlyMap<string, ShellRelationNode>,
): PastSession["holder"] | undefined {
	if (pane.kind === "agent")
		return pane.agentId ? { agentId: pane.agentId } : undefined;
	const shell =
		pane.hmuxIdentity && shells.get(shellNodeKey(pane.hmuxIdentity));
	return shell ? { shell } : undefined;
}

function pastSessionsOf(
	panes: readonly SpacePane[],
	shells: ReadonlyMap<string, ShellRelationNode>,
): PastSession[] {
	const claims = new Map<
		string,
		{
			session: AgentRunParentSessionV1;
			holders: Map<string, PastSession["holder"]>;
		}
	>();
	for (const pane of panes) {
		const holder = pane.hmuxLineage && paneHolder(pane, shells);
		if (!holder) continue;
		for (const session of pane.hmuxLineage ?? []) {
			const key = shellNodeKey(session);
			if (shells.has(key)) continue;
			const claim = claims.get(key) ?? { session, holders: new Map() };
			claim.holders.set(pastSessionHolderKey(holder), holder);
			claims.set(key, claim);
		}
	}
	return [...claims.values()].flatMap(({ session, holders }) =>
		holders.size === 1 ? [{ session, holder: [...holders.values()][0] }] : [],
	);
}

// The projection keeps an unchanged pane's object, so equal nodes hold the
// same panes.
function sameNode(left: ShellRelationNode, right: ShellRelationNode): boolean {
	return (
		left.key === right.key &&
		left.panes.length === right.panes.length &&
		left.panes.every((pane, index) => pane === right.panes[index])
	);
}

function samePastSession(left: PastSession, right: PastSession): boolean {
	return (
		shellNodeKey(left.session) === shellNodeKey(right.session) &&
		pastSessionHolderKey(left.holder) === pastSessionHolderKey(right.holder)
	);
}

const projectPanes = createSpacesPaneProjection();
let cache: {
	layouts?: AppState["layouts"];
	spaces?: AppState["spaces"];
	index: ShellRelationNodeIndex;
} = { index: NO_SHELL_RELATION_NODES };

/** The shell nodes and past Sessions of every Space's saved layout. Equal
 * ones keep the same index, so a selector of it changes only when a shell or
 * a past Session does. */
export function shellRelationNodeIndexOf(
	state: Pick<AppState, "layouts" | "spaces">,
): ShellRelationNodeIndex {
	if (cache.layouts === state.layouts && cache.spaces === state.spaces) {
		return cache.index;
	}
	const next = shellRelationNodeIndex(
		projectPanes(
			state.layouts,
			"",
			state.spaces.map((space) => space.id),
			undefined,
		),
	);
	const previous = cache.index.nodes;
	const index =
		next.nodes.length === previous.length &&
		next.nodes.every((node, i) => sameNode(node, previous[i])) &&
		next.pastSessions.length === cache.index.pastSessions.length &&
		next.pastSessions.every((past, i) =>
			samePastSession(past, cache.index.pastSessions[i]),
		)
			? cache.index
			: next;
	cache = { layouts: state.layouts, spaces: state.spaces, index };
	return index;
}
