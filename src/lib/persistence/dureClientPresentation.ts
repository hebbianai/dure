import { agentIdFromPaneParameters } from "@/lib/workspace/layout/agentPaneParameters";
import { normalizePersistedPaneDefinition, paneContentComponent } from "@/lib/workspace/layout/persistedPaneLayout";
import { savedPaneTitle, type TitledAgent } from "@/lib/workspace/pane/paneTitle";
import { spaceWindowLabel } from "@/lib/workspace/window/windowLabel";

const DURE_CLIENT_PRESENTATION_SCHEMA_VERSION = 3;
const DURE_CLIENT_RUNTIME_BINDING_SCHEMA_VERSION = 1;
export const DURE_CLIENT_PRESENTATION_MAX_SPACES = 64;
export const DURE_CLIENT_PRESENTATION_MAX_PANES_PER_SPACE = 128;
const DURE_CLIENT_PRESENTATION_MAX_TOTAL_PANES = 512;

const MAX_ID_LENGTH = 512;
const MAX_LABEL_LENGTH = 256;
const HMUX_RUNTIMES = new Set([
	"hmux_session_v1",
	"hmux_standalone_v1",
	"hmux_managed_v1",
]);

type RecordValue = Record<string, unknown>;

export interface DureClientRuntimeBindingV1 {
	readonly schemaVersion: 1;
	readonly runtime: string;
	readonly source: "local" | "ssh";
	readonly hostId: string;
	readonly workspaceId: string;
	readonly sessionId: string;
}

export interface DureClientPaneProjectionV2 {
	readonly id: string;
	readonly type:
		| "agent"
		| "terminal"
		| "remote_terminal"
		| "editor"
		| "browser"
		| "tool"
		| "other";
	readonly component: string | null;
	readonly title: string | null;
	readonly agentId: string | null;
	readonly binding: DureClientRuntimeBindingV1 | null;
}

interface DureClientSpaceProjectionV3 {
	readonly id: string;
	readonly name: string;
	readonly kind: "desktop" | "popout";
	readonly windowLabel: string;
	readonly panes: readonly DureClientPaneProjectionV2[];
}

interface PresentationInput {
	readonly spaces: readonly {
		readonly id: string;
		readonly name: string;
		readonly kind?: "popout";
	}[];
	readonly layouts: Readonly<Record<string, unknown>>;
	/** Each Agent's current registry binding and the facts its title reads. */
	readonly agents: readonly (TitledAgent & {
		readonly id: string;
		readonly runtimeBinding?: unknown;
	})[];
	/** A person's title for a pane, by pane id. */
	readonly paneTitles?: Readonly<Record<string, { readonly title: string }>>;
}

function record(value: unknown): RecordValue | null {
	return value !== null && typeof value === "object" && !Array.isArray(value)
		? (value as RecordValue)
		: null;
}

function boundedString(value: unknown, maximum = MAX_ID_LENGTH): string | null {
	if (
		typeof value !== "string" ||
		value.length === 0 ||
		value.length > maximum
	) {
		return null;
	}
	for (const character of value) {
		const code = character.charCodeAt(0);
		if (code < 32 || code === 127) return null;
	}
	return value;
}

/** The session identity a client projection names, read from any Hmux binding. */
export function parseDureClientRuntimeBinding(
	value: unknown,
): DureClientRuntimeBindingV1 | null {
	const candidate = record(value);
	if (!candidate || !HMUX_RUNTIMES.has(String(candidate.runtime))) return null;
	const source = candidate.source;
	const runtime = boundedString(candidate.runtime, 64);
	const hostId = boundedString(candidate.hostId, 256);
	const workspaceId = boundedString(candidate.workspaceId);
	const sessionId = boundedString(candidate.sessionId);
	if (
		(source !== "local" && source !== "ssh") ||
		!runtime ||
		!hostId ||
		!workspaceId ||
		!sessionId
	) {
		return null;
	}
	return {
		schemaVersion: DURE_CLIENT_RUNTIME_BINDING_SCHEMA_VERSION,
		runtime,
		source,
		hostId,
		workspaceId,
		sessionId,
	};
}

function paneType(component: string | null) {
	if (component === "agent") return "agent" as const;
	if (component === "ssh") {
		return "remote_terminal" as const;
	}
	if (component === "terminal") {
		return "terminal" as const;
	}
	if (component === "editor") {
		return "editor" as const;
	}
	if (component === "browser") {
		return "browser" as const;
	}
	if (
		component !== null &&
		[
			"diff",
			"git",
			"graph",
			"onboarding",
			"source-control",
			"mobileSimulator",
		].includes(component)
	) {
		return "tool" as const;
	}
	return "other" as const;
}

/** Resolves an Agent's current registry binding; Agent panes never carry their own. */
type AgentBindingLookup = (agentId: string) => unknown;

/** What a pane's projection reads besides its saved definition. */
interface PaneFacts {
	readonly agentBinding: AgentBindingLookup;
	readonly agent?: (agentId: string) => TitledAgent | undefined;
	readonly paneTitle?: (paneId: string) => string | undefined;
}

function paneProjection(
	id: string,
	value: unknown,
	facts: PaneFacts,
): DureClientPaneProjectionV2 {
	const panel = record(normalizePersistedPaneDefinition(id, value)) ?? {};
	const params = record(panel.params) ?? panel;
	const component = boundedString(paneContentComponent(panel), 128);
	const agentId =
		component === "agent"
			? (agentIdFromPaneParameters(params) ?? null)
			: null;
	return {
		id,
		type: paneType(component),
		component,
		// No view may be mounted to bring the saved title up to date.
		title: boundedString(
			savedPaneTitle({
				paneTitle: facts.paneTitle?.(id),
				agent: agentId ? facts.agent?.(agentId) : undefined,
				savedTitle: typeof panel.title === "string" ? panel.title : undefined,
			}),
			MAX_LABEL_LENGTH,
		),
		agentId,
		binding:
			component === "agent"
				? agentId
					? parseDureClientRuntimeBinding(facts.agentBinding(agentId))
					: null
				: component === "terminal" || component === "ssh"
					? parseDureClientRuntimeBinding(params.binding)
					: null,
	};
}

/** The binding the client projection publishes for one saved pane definition. */
export function dureClientPaneBinding(
	id: string,
	value: unknown,
	agentBinding: AgentBindingLookup,
): DureClientRuntimeBindingV1 | null {
	return paneProjection(id, value, { agentBinding }).binding;
}

/** Whether two projected bindings name the same session on the same Host. */
export function sameDureClientRuntimeBinding(
	left: DureClientRuntimeBindingV1 | null,
	right: DureClientRuntimeBindingV1 | null,
): boolean {
	return (
		left !== null &&
		right !== null &&
		left.runtime === right.runtime &&
		left.source === right.source &&
		left.hostId === right.hostId &&
		left.workspaceId === right.workspaceId &&
		left.sessionId === right.sessionId
	);
}

export function buildDureClientPresentation(input: PresentationInput) {
	const agents = new Map(input.agents.map((agent) => [agent.id, agent]));
	const facts: PaneFacts = {
		agentBinding: (agentId) => agents.get(agentId)?.runtimeBinding,
		agent: (agentId) => agents.get(agentId),
		paneTitle: (paneId) => input.paneTitles?.[paneId]?.title,
	};
	const spaces: DureClientSpaceProjectionV3[] = [];
	let omittedSpaceCount = 0;
	let omittedPaneCount = 0;
	let totalPanes = 0;

	for (const desktop of input.spaces) {
		const id = boundedString(desktop.id);
		const name = boundedString(desktop.name, MAX_LABEL_LENGTH);
		if (!id || !name) {
			omittedSpaceCount += 1;
			continue;
		}
		if (spaces.length >= DURE_CLIENT_PRESENTATION_MAX_SPACES) {
			omittedSpaceCount += 1;
			continue;
		}
		let windowLabel: string;
		try {
			windowLabel = spaceWindowLabel(desktop);
		} catch {
			omittedSpaceCount += 1;
			continue;
		}
		const layout = record(input.layouts[id]);
		const panels = record(layout?.panels) ?? {};
		const panes: DureClientPaneProjectionV2[] = [];
		for (const [panelId, panel] of Object.entries(panels)) {
			const validPanelId = boundedString(panelId);
			if (!validPanelId) {
				omittedPaneCount += 1;
				continue;
			}
			if (
				panes.length >= DURE_CLIENT_PRESENTATION_MAX_PANES_PER_SPACE ||
				totalPanes >= DURE_CLIENT_PRESENTATION_MAX_TOTAL_PANES
			) {
				omittedPaneCount += 1;
				continue;
			}
			panes.push(paneProjection(validPanelId, panel, facts));
			totalPanes += 1;
		}
		spaces.push({
			id,
			name,
			kind: desktop.kind === "popout" ? "popout" : "desktop",
			windowLabel,
			panes,
		});
	}

	return {
		schemaVersion: DURE_CLIENT_PRESENTATION_SCHEMA_VERSION,
		complete: omittedSpaceCount === 0 && omittedPaneCount === 0,
		spaces,
		limits: {
			maxSpaces: DURE_CLIENT_PRESENTATION_MAX_SPACES,
			maxPanesPerSpace: DURE_CLIENT_PRESENTATION_MAX_PANES_PER_SPACE,
			maxTotalPanes: DURE_CLIENT_PRESENTATION_MAX_TOTAL_PANES,
		},
		truncation: {
			spaces: omittedSpaceCount > 0,
			panes: omittedPaneCount > 0,
			omittedSpaceCount,
			omittedPaneCount,
		},
	};
}
