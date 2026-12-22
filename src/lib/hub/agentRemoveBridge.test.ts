import { beforeEach, describe, expect, it, vi } from "vitest";

const { removeAgentWithResourcesMock } = vi.hoisted(() => ({
	removeAgentWithResourcesMock: vi.fn(),
}));

vi.mock("@/lib/agents/resourceLifecycle", () => ({
	removeAgentWithResources: removeAgentWithResourcesMock,
}));

import { answerHubAgentRemove } from "@/lib/hub/agentRemoveBridge";
import { useStore } from "@/store";

describe("answerHubAgentRemove", () => {
	beforeEach(() => {
		vi.clearAllMocks();
		useStore.setState({ agents: [] });
	});

	it("returns agent_unknown when the desktop does not present the agent", async () => {
		const report = vi.fn(async () => true);
		await answerHubAgentRemove(
			{ request_id: "agent-remove-1", agent_id: "missing-agent", action_id: "act-1" },
			report,
		);
		expect(removeAgentWithResourcesMock).not.toHaveBeenCalled();
		expect(report).toHaveBeenCalledWith("agent-remove-1", {
			removed: false,
			code: "agent_unknown",
			detail: "This computer has no such agent",
		});
	});

	it("removes a presented agent through removeAgentWithResources", async () => {
		useStore.setState({
			agents: [{ id: "agent-1" } as never],
		});
		removeAgentWithResourcesMock.mockResolvedValue(undefined);
		const report = vi.fn(async () => true);

		await answerHubAgentRemove(
			{ request_id: "agent-remove-2", agent_id: "agent-1", action_id: "act-2" },
			report,
		);
		expect(removeAgentWithResourcesMock).toHaveBeenCalledWith("agent-1");
		expect(report).toHaveBeenCalledWith("agent-remove-2", { removed: true });
	});

	it("classifies source_retained errors distinctly from generic failures", async () => {
		useStore.setState({
			agents: [{ id: "agent-1" } as never],
		});
		removeAgentWithResourcesMock.mockRejectedValue(
			new Error("agent_runtime_source_retained"),
		);
		const report = vi.fn(async () => true);

		await answerHubAgentRemove(
			{ request_id: "agent-remove-3", agent_id: "agent-1", action_id: "act-3" },
			report,
		);
		expect(report).toHaveBeenCalledWith("agent-remove-3", {
			removed: false,
			code: "source_retained",
			detail: "agent_runtime_source_retained",
		});
	});
});
