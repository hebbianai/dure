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

	it("closes nothing for an agent this desktop does not show", async () => {
		const report = vi.fn(async () => true);
		await answerHubAgentRemove(
			{ request_id: "agent-remove-1", agent_id: "missing-agent" },
			report,
		);
		expect(removeAgentWithResourcesMock).not.toHaveBeenCalled();
		expect(report).toHaveBeenCalledWith("agent-remove-1", {
			removed: false,
			code: "agent_unknown",
			detail: "This desktop shows no such agent",
		});
	});

	it("closes a shown agent through the desktop's own Remove", async () => {
		useStore.setState({
			agents: [{ id: "agent-1" } as never],
		});
		removeAgentWithResourcesMock.mockResolvedValue(undefined);
		const report = vi.fn(async () => true);

		await answerHubAgentRemove(
			{ request_id: "agent-remove-2", agent_id: "agent-1" },
			report,
		);
		expect(removeAgentWithResourcesMock).toHaveBeenCalledWith("agent-1");
		expect(report).toHaveBeenCalledWith("agent-remove-2", { removed: true });
	});

	it("reports a row it could not close", async () => {
		useStore.setState({
			agents: [{ id: "agent-1" } as never],
		});
		removeAgentWithResourcesMock.mockRejectedValue(
			new Error("backend_unreachable"),
		);
		const report = vi.fn(async () => true);

		await answerHubAgentRemove(
			{ request_id: "agent-remove-3", agent_id: "agent-1" },
			report,
		);
		expect(report).toHaveBeenCalledWith("agent-remove-3", {
			removed: false,
			code: "remove_failed",
			detail: "backend_unreachable",
		});
	});
});
