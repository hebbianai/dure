import { describe, expect, it } from "vitest";
import {
	agentHostReferenceIds,
	agentSshHostId,
} from "@/lib/agents/agentHostReferences";
import { agentFixture, managedAgentFixture } from "@/test/agentFixtures";

describe("Agent Host references", () => {
	it("collects only a typed SSH runtime Host authority", () => {
		const agent = agentFixture({
			canonicalSpawn: {
				schemaVersion: 1,
				backendProfileId: "canonical-host",
				operationId: "operation-1",
			},
			runtimeBinding: {
				schemaVersion: 1,
				runtime: "hmux_managed_v1",
				source: "ssh",
				hostId: "runtime-host",
				backendProfileId: "runtime-backend",
				sessionId: "session-1",
				workspaceId: "workspace-1",
				createIdempotencyKey: "create-1",
				commandBridgeNonce: "nonce-1",
			},
			interactionProfile: {
				schemaVersion: 1,
				kind: "structured_protocol",
				backendProfileId: "interaction-host",
				interactionSessionId: "interaction-1",
			},
		});

		expect([...agentHostReferenceIds(agent)]).toEqual(["runtime-host"]);
	});

	it("does not conflate backend profile and SSH Host namespaces", () => {
		const agent = agentFixture({
			canonicalSpawn: {
				schemaVersion: 1,
				backendProfileId: "host-1",
				operationId: "operation-1",
			},
			runtimeBinding: {
				schemaVersion: 1,
				runtime: "hmux_managed_v1",
				source: "local",
				hostId: "local",
				backendProfileId: "host-1",
				sessionId: "session-1",
				workspaceId: "workspace-1",
				createIdempotencyKey: "create-1",
			},
			interactionProfile: {
				schemaVersion: 1,
				kind: "structured_protocol",
				backendProfileId: "host-1",
				interactionSessionId: "interaction-1",
			},
		});

		expect([...agentHostReferenceIds(agent)]).toEqual([]);
	});
});

describe("the SSH Host an Agent runs on", () => {
	const chat = (projectId: string, backendProfileId = "build") =>
		agentFixture({
			projectId,
			interactionProfile: {
				schemaVersion: 1,
				kind: "structured_protocol",
				backendProfileId,
				interactionSessionId: "interaction-1",
			},
		});
	const projects = [
		{ id: "here", kind: "local" as const },
		{ id: "there", kind: "ssh" as const, sshHostId: "host-2" },
	];
	const hostIds = new Map([["build", "host-1"]]);

	it("is its backend's for a Chat agent of no project here", () => {
		expect(agentSshHostId(chat("agent-1"), projects, hostIds)).toBe("host-1");
	});

	it("is unknown for one whose backend names no Host, or while none is known", () => {
		expect(
			agentSshHostId(chat("agent-1", "host-1"), projects, hostIds),
		).toBeUndefined();
		expect(agentSshHostId(chat("agent-1"), projects)).toBeUndefined();
	});

	it("is where its terminal, then its project here, is", () => {
		expect(agentSshHostId(chat("there"), projects, hostIds)).toBe("host-2");
		expect(agentSshHostId(chat("here"), projects, hostIds)).toBeUndefined();
		const local = managedAgentFixture({
			interactionProfile: chat("agent-1").interactionProfile,
		});
		expect(agentSshHostId(local, projects, hostIds)).toBeUndefined();
	});
});
