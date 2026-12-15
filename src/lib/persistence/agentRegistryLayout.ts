// The layout of the agent registry the app publishes for the `dure` CLI and
// other readers (`agents.json`).
//
// It is one JSON document, so every reader can still parse it whole. Its
// lines carry the parts, one each, so a reader can also take it record by
// record: the CLI then needs no more than one agent at a time to find an
// agent, and a record it can't read costs that record, not the registry.
//
//   {"layout":"line-v1", ...every other field...,
//   "clientPresentation":{...},
//   "agents":[
//   {...one agent...},
//   {...the last agent...}
//   ]}
//
// A later layout changes the marker; readers that don't know it parse the
// document whole.

export const AGENT_REGISTRY_LAYOUT = "line-v1";

export interface PublishedAgentRegistry {
	readonly agents: readonly unknown[];
	readonly clientPresentation: unknown;
	readonly [field: string]: unknown;
}

/** `registry` in the `line-v1` layout. */
export function serializeAgentRegistry(
	registry: PublishedAgentRegistry,
): string {
	const { agents, clientPresentation, layout: _replaced, ...fields } = registry;
	const header = JSON.stringify({ layout: AGENT_REGISTRY_LAYOUT, ...fields });
	const lines = [
		`${header.slice(0, -1)},`,
		`"clientPresentation":${JSON.stringify(clientPresentation ?? null)},`,
		`"agents":[`,
		...agents.map(
			(agent, index) =>
				`${JSON.stringify(agent)}${index < agents.length - 1 ? "," : ""}`,
		),
		"]}",
	];
	return `${lines.join("\n")}\n`;
}
