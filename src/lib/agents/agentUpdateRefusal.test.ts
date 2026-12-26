import { afterEach, describe, expect, it, vi } from "vitest";
import { agentUpdateRefusal } from "@/lib/agents/agentUpdateRefusal";
import { currentLang, setLang, t } from "@/lib/i18n";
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

	it("keeps a refused cloud conversation readable", () => {
		const previous = currentLang();
		try {
			setLang("en");
			expect(agentUpdateRefusal("agent-1", refusal("cloud_not_resumable"))).toBe(
				"This cloud agent can't be restarted. You can still read its conversation.",
			);
		} finally {
			setLang(previous);
		}
	});

	it("says why a session was kept on its own login in the app's sentence", () => {
		const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
		const kept = new DureAgentRuntimeSourceActiveError(
			refusal("agent_runtime_source_retained", {
				reasonCode: "managed_provider_credential_stale",
			}),
		);

		expect(kept.loginFailure).toBeDefined();
		expect(agentUpdateRefusal("agent-1", kept)).toBe(kept.message);
		expect(kept.message).toBe(
			t("agents.runtime.sourceKeptLogin", {
				reason: t("agents.runtime.keptLogin.stale"),
			}),
		);
		expect(warn).not.toHaveBeenCalled();
	});

	it("says that another session's claim on the conversation kept a session, in the app's sentence (#2880)", () => {
		const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
		const kept = new DureAgentRuntimeSourceActiveError(
			refusal("agent_runtime_source_retained", {
				reasonCode: "hmux_managed_conversation_writer_conflict",
			}),
		);

		expect(agentUpdateRefusal("agent-1", kept)).toBe(
			t("agents.runtime.sourceKeptWriter"),
		);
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
				"[agent update] no sentence for this answer",
				{
					agentId: "agent-1",
					code: "agent_runtime_source_busy",
					reason: "agent_new_reason",
					message: "agent_runtime_source_busy",
				},
			],
			[
				"[agent update] no sentence for this answer",
				{
					agentId: "agent-2",
					code: undefined,
					reason: undefined,
					message: "request timed out",
				},
			],
			[
				"[agent update] no sentence for this answer",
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
