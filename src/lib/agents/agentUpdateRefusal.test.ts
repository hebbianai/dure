import { afterEach, describe, expect, it, vi } from "vitest";
import { agentUpdateRefusal } from "@/lib/agents/agentUpdateRefusal";
import { t } from "@/lib/i18n";
import { DureAgentRuntimeSourceActiveError } from "@/lib/ipc/dureAgentRuntime";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";

const refusal = (code: string, details?: Record<string, unknown>) =>
	new DureBackendRequestError(
		code,
		code,
		{ kind: "operation", disposition: "retry_same" },
		details,
	);

afterEach(() => vi.restoreAllMocks());

describe("agentUpdateRefusal", () => {
	it("says in the app's words a refusal it has a sentence for, however it arrives", () => {
		const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
		const code = "agent_runtime_provider_conversation_unavailable";

		expect(agentUpdateRefusal("agent-1", refusal(code))).toBe(
			t("agents.update.state.conversationUnknown"),
		);
		expect(
			agentUpdateRefusal(
				"agent-1",
				new DureAgentRuntimeSourceActiveError(refusal(code)),
			),
		).toBe(t("agents.update.state.conversationUnknown"));
		expect(warn).not.toHaveBeenCalled();
	});

	it("says nothing of a code or text it has no sentence for, and logs them instead", () => {
		const warn = vi.spyOn(console, "warn").mockImplementation(() => {});

		expect(
			agentUpdateRefusal(
				"agent-1",
				refusal("agent_runtime_source_busy", {
					reasonCode: "agent_new_reason",
				}),
			),
		).toBe("");
		expect(agentUpdateRefusal("agent-2", new Error("request timed out"))).toBe(
			"",
		);
		expect(agentUpdateRefusal("agent-3", "offline")).toBe("");
		expect(warn.mock.calls).toEqual([
			[
				"[agent update] not updated",
				{
					agentId: "agent-1",
					code: "agent_runtime_source_busy",
					reason: "agent_new_reason",
					message: "agent_runtime_source_busy",
				},
			],
			[
				"[agent update] not updated",
				{
					agentId: "agent-2",
					code: undefined,
					reason: undefined,
					message: "request timed out",
				},
			],
			[
				"[agent update] not updated",
				{
					agentId: "agent-3",
					code: undefined,
					reason: undefined,
					message: "offline",
				},
			],
		]);
	});
});
