// Plain shells as nodes of the relation forest. `dure run` started in a
// plain shell pane records that pane's Hmux Session as the Run's parent
// (cli/lib/run-parent.mjs). The shell has no Agent record, so the node is the
// Session itself; the panes that show it are its attributes, so moving or
// reattaching a pane keeps the node, and two panes showing one Session are
// one node. The panes are the ones the Spaces list interprets
// (spacesPaneProjection), read from the saved layouts, so every reader of the
// forest sees the same shells. The module imports no React.
import type { AgentRunParentSessionV1 } from "@/lib/agents/agentRunParent";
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

/** Every shell node, and each by its key. */
export interface ShellRelationNodeIndex {
	/** In the order their first pane comes in. */
	readonly nodes: readonly ShellRelationNode[];
	readonly byKey: ReadonlyMap<string, ShellRelationNode>;
}

function isShellPane(pane: SpacePane): pane is ShellPane {
	return pane.kind !== "agent";
}

function shellRelationNodeIndex(
	panes: readonly SpacePane[],
): ShellRelationNodeIndex {
	const byKey = new Map<string, ShellRelationNode>();
	for (const pane of panes) {
		if (!isShellPane(pane) || !pane.hmuxIdentity) continue;
		const session = {
			sessionId: pane.hmuxIdentity.sessionId,
			workspaceId: pane.hmuxIdentity.workspaceId,
		};
		const key = shellNodeKey(session);
		const node = byKey.get(key);
		byKey.set(key, { key, session, panes: [...(node?.panes ?? []), pane] });
	}
	return { nodes: [...byKey.values()], byKey };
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

const projectPanes = createSpacesPaneProjection();
let cache: {
	layouts?: AppState["layouts"];
	spaces?: AppState["spaces"];
	index: ShellRelationNodeIndex;
} = { index: { nodes: [], byKey: new Map() } };

/** The shell nodes of every Space's saved layout. Equal nodes keep the same
 * index, so a selector of it changes only when a shell does. */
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
		next.nodes.every((node, i) => sameNode(node, previous[i]))
			? cache.index
			: next;
	cache = { layouts: state.layouts, spaces: state.spaces, index };
	return index;
}
