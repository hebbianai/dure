// @vitest-environment jsdom

import { renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";
import { useAgentAccountName } from "@/components/agents/useAgentRowFacts";
import { useStore } from "@/store";
import { managedAgentFixture, managedBindingFixture } from "@/test/agentFixtures";
import type { Agent, Project } from "@/types";

const local = { id: "project-1", name: "repo", path: "/repo", kind: "local", isRepo: true } as Project;
const remote = {
	id: "project-remote", name: "srv", path: "/srv/app", kind: "ssh", sshHostId: "host-1", isRepo: true,
} as Project;

/** An agent on the login registered under its folder's name. */
const onFolder = managedAgentFixture({
	provider: "claude",
	projectId: local.id,
	runtimeBinding: managedBindingFixture({ credentialId: "claude-work" }),
});

describe("useAgentAccountName (#3901)", () => {
	beforeEach(() => {
		useStore.setState({
			projects: [local, remote],
			accounts: [
				{ id: "acc-1", provider: "claude", name: "Personal", dir: "/profiles/claude-work" },
			],
		});
	});

	it("names the account that uses the folder for an agent on this computer's logins", () => {
		expect(renderHook(() => useAgentAccountName(onFolder)).result.current).toBe("Personal");
		expect(renderHook(() => useAgentAccountName(undefined)).result.current).toBeUndefined();
	});

	it("keeps the ID for an agent a remote backend runs: that folder is the backend's own", () => {
		const onBackend: Agent = {
			...onFolder,
			projectId: remote.id,
			runtimeBinding: {
				...onFolder.runtimeBinding, source: "ssh", hostId: "host-1", backendProfileId: "remote-box",
			} as Agent["runtimeBinding"],
		};
		expect(renderHook(() => useAgentAccountName(onBackend)).result.current).toBe("claude-work");
	});
});
