import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import {
	AGENT_REGISTRY_LAYOUT,
	type PublishedAgentRegistry,
	serializeAgentRegistry,
} from "./agentRegistryLayout";

const fixture = (name: string) =>
	readFileSync(
		new URL(`../../../scripts/fixtures/${name}`, import.meta.url),
		"utf8",
	);
const sample = JSON.parse(
	fixture("agent-registry-sample.json"),
) as PublishedAgentRegistry;

describe("the agent registry layout", () => {
	it("writes the shared vector the CLI's reader is tested on", () => {
		expect(serializeAgentRegistry(sample)).toBe(
			fixture("agent-registry-line-v1.json"),
		);
	});

	it("stays one JSON document that parses back to the registry", () => {
		const { layout, ...registry } = JSON.parse(serializeAgentRegistry(sample));
		expect(layout).toBe(AGENT_REGISTRY_LAYOUT);
		expect(registry).toEqual(sample);
	});

	it("puts each agent on a line of its own, whatever its text holds", () => {
		const lines = serializeAgentRegistry(sample).trimEnd().split("\n");
		expect(lines[0].startsWith(`{"layout":"${AGENT_REGISTRY_LAYOUT}",`)).toBe(
			true,
		);
		expect(lines[1].startsWith(`"clientPresentation":`)).toBe(true);
		expect(lines[2]).toBe(`"agents":[`);
		const agents = lines
			.slice(3, -1)
			.map((line) => JSON.parse(line.replace(/,$/, "")));
		expect(agents).toEqual(sample.agents);
		expect(lines[lines.length - 1]).toBe("]}");
	});

	it("writes a registry without agents or a presentation", () => {
		const empty = {
			version: 3,
			agents: [],
			clientPresentation: null,
			projects: [],
		};
		expect(serializeAgentRegistry(empty)).toBe(
			`{"layout":"line-v1","version":3,"projects":[],\n"clientPresentation":null,\n"agents":[\n]}\n`,
		);
		const { layout: _layout, ...parsed } = JSON.parse(
			serializeAgentRegistry(empty),
		);
		expect(parsed).toEqual(empty);
	});

	it("keeps its own marker over one the registry carries", () => {
		const marked = { ...sample, layout: "older" };
		expect(JSON.parse(serializeAgentRegistry(marked)).layout).toBe(
			AGENT_REGISTRY_LAYOUT,
		);
	});
});
