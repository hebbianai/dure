import { beforeEach, expect, it, vi } from "vitest";
import { readAgentProjectMoveRefusal } from "@/lib/agents/agentProjectMoveRefusalRead";
import { hmuxManagedBinding } from "@/lib/terminal/terminalBinding";
import { managedAgentFixture } from "@/test/agentFixtures";

const f = vi.hoisted(() => ({ refusal: vi.fn(), client: vi.fn() }));
vi.mock("@/lib/ipc/dureAgentProjectMove", () => ({
	createAgentProjectMoveClient: f.client,
}));

const agent = managedAgentFixture({
	runtimeBinding: hmuxManagedBinding("session-1", "workspace-1"),
});
const project = {
	id: agent.projectId,
	name: "Project",
	path: "/repo",
	kind: "local" as const,
	isRepo: true,
};

beforeEach(() => {
	vi.clearAllMocks();
	f.client.mockReturnValue({ refusal: f.refusal });
});

it("asks the agent's own backend", async () => {
	f.refusal.mockResolvedValue("agent_project_move_provider_version_unsupported");
	expect(await readAgentProjectMoveRefusal(agent, project)).toBe(
		"agent_project_move_provider_version_unsupported",
	);
	expect(f.client).toHaveBeenCalledWith({ profileId: "local" });
	expect(f.refusal).toHaveBeenCalledWith(agent.id);
});

it("gives no reason when the backend doesn't declare the read or answer it", async () => {
	f.refusal.mockRejectedValue(
		new Error("backend_transport_profile_capability_missing"),
	);
	expect(await readAgentProjectMoveRefusal(agent, project)).toBeNull();
});
