import { describe, expect, expectTypeOf, it } from "vitest";
import {
	type AgentRuntimeLaunchSelectionUpdateV1,
	agentRuntimeLaunchFailure,
	agentRuntimeLaunchRejected,
} from "@/lib/agents/agentRuntimeLaunchSelection";
import { t } from "@/lib/i18n";
import {
	DureAgentRuntimeChangeRefusal,
	type DureAgentRuntimeLaunchSelectionTargetV1,
	DureAgentRuntimeSourceActiveError,
} from "@/lib/ipc/dureAgentRuntime";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";

describe("Agent runtime launch selection", () => {
	it("accepts only source-derived updates rather than stale full snapshots", () => {
		expectTypeOf<AgentRuntimeLaunchSelectionUpdateV1>().toBeFunction();
		expectTypeOf<DureAgentRuntimeLaunchSelectionTargetV1>().not.toExtend<AgentRuntimeLaunchSelectionUpdateV1>();
	});
});

describe("a launch-settings change the backend refused (#2662)", () => {
	const answer = new DureBackendRequestError(
		"agent_runtime_transition_conflict",
		"The runtime changed.",
		{ kind: "operation", disposition: "retry_same" },
	);

	it("answers refused when a read after it found nothing changed", () => {
		expect(
			agentRuntimeLaunchRejected(new DureAgentRuntimeChangeRefusal(answer)),
		).toMatchObject({
			outcome: "refused",
			error: { code: answer.code, retryable: true },
		});
	});

	it("says a refusal the backend calls final can't be tried again", () => {
		const final = new DureBackendRequestError(
			"agent_runtime_window_refused",
			"Refused here.",
			{ kind: "operation", disposition: "terminal" },
		);
		expect(
			agentRuntimeLaunchRejected(new DureAgentRuntimeChangeRefusal(final)),
		).toMatchObject({
			outcome: "refused",
			error: { code: final.code, retryable: false },
		});
	});

	it("tells a person that nothing changed only when that is known", () => {
		expect(
			agentRuntimeLaunchFailure(new DureAgentRuntimeChangeRefusal(answer)),
		).toEqual({
			detail: answer.message,
			message: t("agents.runtime.pickRefused"),
		});
		expect(agentRuntimeLaunchFailure(answer).message).toBe(
			t("agents.runtime.pickFailed"),
		);
	});

	// A permission mode never waits for the agent's rest (#3902): nothing
	// applies later, so the busy refusal says to pick again.
	it("tells a person whose permission pick met a running turn to pick again", () => {
		const active = (code: string, reasonCode?: string) =>
			new DureAgentRuntimeSourceActiveError(
				new DureBackendRequestError(
					code,
					code,
					{ kind: "operation", disposition: "terminal" },
					reasonCode === undefined ? undefined : { reasonCode },
				),
			);
		const busy = active("agent_runtime_source_busy", "agent_working");
		const words = t("agents.runtime.permissionsBusyRefused");
		expect(agentRuntimeLaunchFailure(busy, true)).toEqual({
			detail: words,
			message: words,
		});
		// The stop that found the turn running names the same reason.
		expect(
			agentRuntimeLaunchFailure(
				active("agent_runtime_source_retained", "agent_working"),
				true,
			).message,
		).toBe(words);
		// Any other pick says what it said.
		expect(agentRuntimeLaunchFailure(busy).message).toBe(
			t("agents.runtime.sourceActive"),
		);
		// Busy for another reason, no turn ends: the refusal keeps its words.
		for (const reason of [
			"agent_background_work",
			"agent_attention_required",
			"controller_input_pending",
			undefined,
		]) {
			expect(
				agentRuntimeLaunchFailure(
					active("agent_runtime_source_busy", reason),
					true,
				).message,
			).toBe(t("agents.runtime.sourceActive"));
		}
		// So does a session a stop kept without saying why.
		expect(
			agentRuntimeLaunchFailure(active("agent_runtime_source_retained"), true)
				.message,
		).toBe(t("agents.runtime.sourceRetained"));
	});

	it("leaves the outcome open otherwise", () => {
		expect(agentRuntimeLaunchRejected(answer)).toMatchObject({
			outcome: "failed",
			error: { code: "agent_runtime_switch_unconfirmed", retryable: false },
		});
	});
});
