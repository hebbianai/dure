import { describe, expect, it } from "vitest";
import { agentOnHost } from "@/lib/hub/agentOnHost";
import type { Agent, Project } from "@/types";

const projects = [
	{ id: "here", kind: "local" },
	{ id: "there", kind: "ssh", sshHostId: "ssh:build-box" },
] as unknown as Project[];

const on = (agent: object) =>
	agentOnHost(agent as Agent, projects, new Map([["build", "ssh:build-box"]]));

describe("agentOnHost", () => {
	it("names the Host and the backend an agent runs on there", () => {
		const there = { boxId: "ssh:build-box", profileId: "build" };
		expect(
			on({
				projectId: "there",
				runtimeBinding: {
					runtime: "hmux_managed_v1",
					source: "ssh",
					hostId: "ssh:build-box",
					backendProfileId: "build",
				},
			}),
		).toEqual(there);
		// A Chat agent has no terminal binding: it runs where its project is.
		expect(
			on({
				projectId: "there",
				interactionProfile: {
					kind: "structured_protocol",
					backendProfileId: "build",
				},
			}),
		).toEqual(there);
		// Or, without a project here, where its backend is.
		expect(
			on({
				projectId: "not-added",
				interactionProfile: {
					kind: "structured_protocol",
					backendProfileId: "build",
				},
			}),
		).toEqual(there);
	});

	it("names none for an agent here, or on a server no backend there runs", () => {
		expect(
			on({
				projectId: "here",
				runtimeBinding: { runtime: "hmux_managed_v1", source: "local" },
			}),
		).toBeUndefined();
		expect(
			on({
				projectId: "there",
				runtimeBinding: {
					runtime: "hmux_managed_v1",
					source: "ssh",
					hostId: "ssh:build-box",
				},
			}),
		).toBeUndefined();
		expect(
			on({
				projectId: "not-added",
				interactionProfile: {
					kind: "structured_protocol",
					backendProfileId: "nobody-knows",
				},
			}),
		).toBeUndefined();
	});
});
