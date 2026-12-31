import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { describe, expect, it, vi } from "vitest";
import {
	answerNativeAgentApproval,
	answerNativeAgentQuestion,
	answerNativeAgentQuestions,
	sendNativeAgentPrompt,
} from "@/lib/ipc/dureAgentNativeInput";
import {
	agentRuntimeBackendEnvelope as envelope,
	agentRuntimeProjectionContext as projectionContext,
	nativeRuntimeReceipt,
} from "@/test/dureAgentRuntimeFixtures";

const target = {
	agentId: "agent-1",
	backendProfileId: "local",
	expectedTerminalEpoch: "terminal-1",
} as const;

function projection(
	receipt: unknown = nativeRuntimeReceipt(
		{ kind: "provider_default" },
		4,
		"native-launch-1",
	),
) {
	const source = envelope();
	return {
		...source,
		result: {
			state: "stable",
			schemaVersion: 1,
			projectionContext: projectionContext(),
			receipt,
		},
	};
}

function inputResponse(receipt: Record<string, unknown>) {
	return {
		...envelope(),
		result: { schemaVersion: 1, receipt },
	};
}

describe("native agent prompt input", () => {
	it("reads the exact selection first and sends one prompt on that route", async () => {
		const invokeCommand = vi
			.fn()
			.mockResolvedValueOnce(projection())
			.mockResolvedValueOnce(
				inputResponse({
					terminalEpoch: "terminal-1",
					state: "written_to_pty",
					recordId: "17",
				}),
			);

		await expect(
			sendNativeAgentPrompt(target, "Ship it", { invokeCommand }),
		).resolves.toEqual({ terminalEpoch: "terminal-1", recordId: "17" });
		expect(invokeCommand).toHaveBeenCalledTimes(2);
		expect(invokeCommand.mock.calls[0][1]).toMatchObject({
			operation: "agent_runtime.projection.inspect",
			body: { schemaVersion: 1, agentId: "agent-1" },
		});
		expect(invokeCommand.mock.calls[1][1]).toEqual({
			route: { kind: "exact", authority: envelope().routeAuthority },
			operation: "agent_runtime.native.input",
			body: {
				schemaVersion: 1,
				agentId: "agent-1",
				expectedSelectionRevision: 4,
				expectedTerminalEpoch: "terminal-1",
				text: "Ship it",
				keepDuringHandover: true,
			},
		});
	});

	it("refuses without writing when the runtime is not the presented terminal", async () => {
		const replaced = nativeRuntimeReceipt(
			{ kind: "provider_default" },
			4,
			"native-launch-1",
		);
		replaced.authority.authority.terminalEpoch = "terminal-2";
		for (const observed of [projection(replaced), envelope()]) {
			const invokeCommand = vi.fn().mockResolvedValueOnce(
				"state" in observed.result
					? observed
					: {
							...observed,
							result: {
								...observed.result,
								state: "stable",
								projectionContext: projectionContext(),
							},
						},
			);
			await expect(
				sendNativeAgentPrompt(target, "Ship it", { invokeCommand }),
			).rejects.toMatchObject({ code: "agent_runtime_native_changed" });
			expect(invokeCommand).toHaveBeenCalledTimes(1);
		}
	});

	it("surfaces the Host refusal token unchanged", async () => {
		const invokeCommand = vi
			.fn()
			.mockResolvedValueOnce(projection())
			.mockRejectedValueOnce({
				code: "hmux_agent_prompt_refused",
				message: "Hmux Host refused the agent prompt (3)",
				details: { disposition: "terminal" },
			});
		await expect(
			sendNativeAgentPrompt(target, "Ship it", { invokeCommand }),
		).rejects.toMatchObject({ code: "hmux_agent_prompt_refused" });
	});

	it.each([
		{ terminalEpoch: "terminal-2", state: "written_to_pty" },
		{ terminalEpoch: "terminal-1", state: "queued" },
	])("does not report an unconfirmed write as sent (%o)", async (receipt) => {
		const invokeCommand = vi
			.fn()
			.mockResolvedValueOnce(projection())
			.mockResolvedValueOnce(inputResponse(receipt));
		await expect(
			sendNativeAgentPrompt(target, "Ship it", { invokeCommand }),
		).rejects.toMatchObject({ code: "agent_runtime_native_input_unconfirmed" });
	});

	it.each(["", "   ", "nul\0byte", "x".repeat(64 * 1024 + 1)])(
		"rejects an invalid prompt before any request",
		async (text) => {
			const invokeCommand = vi.fn();
			await expect(
				sendNativeAgentPrompt(target, text, { invokeCommand }),
			).rejects.toMatchObject({ code: "agent_runtime_native_request_invalid" });
			expect(invokeCommand).not.toHaveBeenCalled();
		},
	);
});

describe("native agent approval answer", () => {
	it("reads the exact selection first and sends one answer for the approval it names", async () => {
		const invokeCommand = vi
			.fn()
			.mockResolvedValueOnce(projection())
			.mockResolvedValueOnce(
				inputResponse({
					terminalEpoch: "terminal-1",
					attentionId: "attention-3",
					state: "written_to_pty",
				}),
			);

		await expect(
			answerNativeAgentApproval(target, "attention-3", "approve", {
				invokeCommand,
			}),
		).resolves.toEqual({
			terminalEpoch: "terminal-1",
			attentionId: "attention-3",
		});
		expect(invokeCommand).toHaveBeenCalledTimes(2);
		expect(invokeCommand.mock.calls[1][1]).toEqual({
			route: { kind: "exact", authority: envelope().routeAuthority },
			operation: "agent_runtime.native.answer",
			body: {
				schemaVersion: 1,
				agentId: "agent-1",
				expectedSelectionRevision: 4,
				expectedTerminalEpoch: "terminal-1",
				attentionId: "attention-3",
				choice: "approve",
			},
		});
	});

	it("treats a receipt for another approval as unconfirmed", async () => {
		const invokeCommand = vi
			.fn()
			.mockResolvedValueOnce(projection())
			.mockResolvedValueOnce(
				inputResponse({
					terminalEpoch: "terminal-1",
					attentionId: "attention-4",
					state: "written_to_pty",
				}),
			);
		await expect(
			answerNativeAgentApproval(target, "attention-3", "deny", {
				invokeCommand,
			}),
		).rejects.toMatchObject({
			code: "agent_runtime_native_answer_unconfirmed",
		});
	});

	it("refuses an unusable answer before asking the backend", async () => {
		const invokeCommand = vi.fn();
		await expect(
			answerNativeAgentApproval(target, "", "approve", { invokeCommand }),
		).rejects.toMatchObject({ code: "agent_runtime_native_request_invalid" });
		await expect(
			answerNativeAgentApproval(target, "attention-3", "maybe" as "approve", {
				invokeCommand,
			}),
		).rejects.toMatchObject({ code: "agent_runtime_native_request_invalid" });
		// "Always allow" goes with the rule it saves, and nothing else does.
		for (const [choice, alwaysRule] of [
			["approve_always", undefined],
			["approve_always", ""],
			["approve", "Bash(npm run *)"],
		] as const) {
			await expect(
				answerNativeAgentApproval(target, "attention-3", choice, {
					alwaysRule,
					invokeCommand,
				}),
			).rejects.toMatchObject({ code: "agent_runtime_native_request_invalid" });
		}
		expect(invokeCommand).not.toHaveBeenCalled();
	});

	it("sends Always allow with the rule the card showed", async () => {
		const invokeCommand = vi
			.fn()
			.mockResolvedValueOnce(projection())
			.mockResolvedValueOnce(
				inputResponse({
					terminalEpoch: "terminal-1",
					attentionId: "attention-3",
					state: "written_to_pty",
				}),
			);
		await answerNativeAgentApproval(target, "attention-3", "approve_always", {
			alwaysRule: "Bash(npm run *)",
			invokeCommand,
		});
		expect(invokeCommand.mock.calls[1][1].body).toMatchObject({
			choice: "approve_always",
			alwaysRule: "Bash(npm run *)",
		});
	});
});

describe("native agent answers to all questions of an ask", () => {
	const answers = [
		{ question: "Which database?", labels: ["SQLite"] },
		{
			question: "어떤 검사?",
			labels: ["린트, 빠르게", " Types"],
			ownWords: " and the docs ",
		},
	];
	const answered = (receipt: Record<string, unknown>) =>
		vi
			.fn()
			.mockResolvedValueOnce(projection())
			.mockResolvedValueOnce(
				inputResponse({
					terminalEpoch: "terminal-1",
					attentionId: "attention-8",
					state: "handed_over",
					...receipt,
				}),
			);

	it("sends the list as it is, once", async () => {
		const invokeCommand = answered({});
		await expect(
			answerNativeAgentQuestions(target, "attention-8", answers, {
				invokeCommand,
			}),
		).resolves.toEqual({
			terminalEpoch: "terminal-1",
			attentionId: "attention-8",
		});
		expect(invokeCommand).toHaveBeenCalledTimes(2);
		expect(invokeCommand.mock.calls[1][1]).toEqual({
			route: { kind: "exact", authority: envelope().routeAuthority },
			operation: "agent_runtime.native.answer_questions",
			body: {
				schemaVersion: 1,
				agentId: "agent-1",
				expectedSelectionRevision: 4,
				expectedTerminalEpoch: "terminal-1",
				attentionId: "attention-8",
				answers,
			},
		});
	});

	it("takes only the Host's word that it has them as sent", async () => {
		for (const receipt of [
			{ state: "written_to_pty" },
			{ attentionId: "attention-9" },
		]) {
			await expect(
				answerNativeAgentQuestions(target, "attention-8", answers, {
					invokeCommand: answered(receipt),
				}),
			).rejects.toMatchObject({
				code: "agent_runtime_native_answer_unconfirmed",
			});
		}
	});
});

it("only offers a retry for a known schedule notice on the observed terminal", async () => {
	const { createDureAgentRuntimeClient } = await import("./dureAgentRuntime");
	for (const [state, handover] of [["failed"], ["uncertain"], ["uncertain", true], ["future"], []] as [string?, true?][]) {
		const receipt = nativeRuntimeReceipt({ kind: "provider_default" }, 4, "native-launch-1");
		const scheduleNotice = state && { state, revision: 2, ...(handover && { handover }) };
		const invokeCommand = vi.fn().mockResolvedValue(projection({ ...receipt, scheduleNotice }));
		const result = await createDureAgentRuntimeClient({ invokeCommand }).inspect(target.agentId);
		expect(result.state).toBe("stable");
		expect(result).toHaveProperty("interactionProfile", "native_cli");
		expect("scheduleNotice" in result ? result.scheduleNotice : undefined).toEqual(
			state === "future" ? undefined : scheduleNotice,
		);
	}
	// The word to continue a stopped turn comes in a field of its own (#4621).
	const receipt = nativeRuntimeReceipt({ kind: "provider_default" }, 4, "native-launch-1");
	const invokeCommand = vi.fn().mockResolvedValue(projection({ ...receipt, turnNotice: { state: "failed", revision: 2 } }));
	expect(await createDureAgentRuntimeClient({ invokeCommand }).inspect(target.agentId))
		.toHaveProperty("scheduleNotice", { state: "failed", revision: 2, turn: true });
});

it("says a terminal's move to its provider where nothing is left to tell (#2857)", async () => {
	const { createDureAgentRuntimeClient } = await import("./dureAgentRuntime");
	const inspected = async (over: Record<string, unknown>) => {
		const receipt = nativeRuntimeReceipt({ kind: "provider_default" }, 4, "native-launch-1");
		const invokeCommand = vi.fn().mockResolvedValue(projection({ ...receipt, movedFromProvider: "claude", continuesTurnStoppedBy: "usage_limit", ...over }));
		const result = await createDureAgentRuntimeClient({ invokeCommand }).inspect(target.agentId);
		return "scheduleNotice" in result ? result.scheduleNotice : undefined;
	};
	expect(await inspected({})).toMatchObject({ state: "moved", from: "claude", stoppedBy: "usage_limit" });
	expect(await inspected({ movedFromProvider: "a-later-provider" })).toBeUndefined();
	expect(await inspected({ scheduleNotice: { state: "failed", revision: 2, handover: true } })).toMatchObject({ state: "failed" });
});

it("sends only the offered schedule revision on the same route and selection", async () => {
	const retry = {
		retryScheduleNoticeRevision: 3,
		selectionRevision: 4,
		routeAuthority: envelope().routeAuthority,
	};
	const native = nativeRuntimeReceipt({ kind: "provider_default" }, 4, "native-launch-1");
	const observed = projection({ ...native, scheduleNotice: { state: "uncertain", revision: 3 } });
	const invokeCommand = vi.fn()
		.mockResolvedValueOnce(observed)
		.mockResolvedValueOnce(inputResponse({ terminalEpoch: "terminal-1", state: "written_to_pty" }));
	await sendNativeAgentPrompt(target, retry, { invokeCommand });
	expect(invokeCommand.mock.calls[1][1]).toEqual({
		operation: "agent_runtime.native.input",
		route: { kind: "exact", authority: retry.routeAuthority },
		body: {
			schemaVersion: 1, agentId: target.agentId, expectedSelectionRevision: 4,
			expectedTerminalEpoch: "terminal-1", retryScheduleNoticeRevision: 3,
		},
	});
	for (const [response, input] of [
		[projection(), retry],
		[observed, { ...retry, retryScheduleNoticeRevision: 2 }],
		[observed, { ...retry, selectionRevision: 3 }],
		[observed, { ...retry, routeAuthority: { ...retry.routeAuthority, revision: "stale" } }],
	] as const) {
		const invokeCommand = vi.fn().mockResolvedValueOnce(response);
		await expect(sendNativeAgentPrompt(target, input, { invokeCommand })).rejects.toMatchObject({
			code: "agent_runtime_native_changed",
		});
		expect(invokeCommand).toHaveBeenCalledTimes(1);
	}
});

it("accepts a durable inbox receipt while a handover holds terminal input", async () => {
	const invokeCommand = vi
		.fn()
		.mockResolvedValueOnce(projection())
		.mockResolvedValueOnce(
			inputResponse({ terminalEpoch: "terminal-1", state: "kept_in_inbox" }),
		);
	await expect(
		sendNativeAgentPrompt(target, "Keep me", { invokeCommand }),
	).resolves.toEqual({ terminalEpoch: "terminal-1", recordId: null });
});

it("sends without the handover field to a backend that has no handovers", async () => {
	const missing = {
		code: "backend_transport_capability_missing",
		message: "missing",
		details: { capability: "agent_runtime.reduce_context.v1" },
	};
	const written = inputResponse({
		terminalEpoch: "terminal-1",
		state: "written_to_pty",
	});
	const invokeCommand = vi
		.fn()
		.mockResolvedValueOnce(projection())
		.mockRejectedValueOnce(missing)
		.mockResolvedValueOnce(written);
	await sendNativeAgentPrompt(target, "Ship it", { invokeCommand });
	expect(invokeCommand.mock.calls[1][1].body.keepDuringHandover).toBe(true);
	expect(invokeCommand.mock.calls[2][1].body).toEqual({
		schemaVersion: 1,
		agentId: "agent-1",
		expectedSelectionRevision: 4,
		expectedTerminalEpoch: "terminal-1",
		text: "Ship it",
	});
	// Any other failure may have written the text: never send it again.
	const failing = vi
		.fn()
		.mockResolvedValueOnce(projection())
		.mockRejectedValueOnce({ code: "backend_transport_eof", message: "eof" });
	await expect(
		sendNativeAgentPrompt(target, "Ship it", { invokeCommand: failing }),
	).rejects.toBeInstanceOf(DureBackendRequestError);
	expect(failing).toHaveBeenCalledTimes(2);
});

it("saves only by the separate local answer, never by a matching option on a normal question", async () => {
	const option = "Always resume full session as-is";
	for (const rememberResume of [false, true]) {
		const invokeCommand = vi.fn().mockResolvedValueOnce(projection()).mockResolvedValueOnce(
			inputResponse({ terminalEpoch: "terminal-1", attentionId: "menu", state: "written_to_pty" }),
		);
		await answerNativeAgentQuestion(target, "menu", "Resume this long conversation?", option, { invokeCommand, rememberResume });
		expect(invokeCommand.mock.calls[1][1]).toMatchObject({
			route: { kind: "exact", authority: envelope().routeAuthority },
			operation: rememberResume ? "agent_runtime.resume_choice.answer" : "agent_runtime.native.answer_question",
			body: { option, attentionId: "menu", expectedSelectionRevision: 4, expectedTerminalEpoch: "terminal-1" },
		});
	}
	const invokeCommand = vi.fn();
	await expect(answerNativeAgentQuestion({ ...target, backendProfileId: "server" }, "menu",
		"Resume this long conversation?", option, { invokeCommand, rememberResume: true }))
		.rejects.toMatchObject({ code: "agent_runtime_native_request_invalid" });
	expect(invokeCommand).not.toHaveBeenCalled();
});

it("accepts only known automatic choices from the native inspection", async () => {
	const { createDureAgentRuntimeClient } = await import("./dureAgentRuntime");
	for (const resumeFromPreference of ["summary", "full", "ask", undefined]) {
		const receipt = nativeRuntimeReceipt({ kind: "provider_default" }, 4, "native-launch-1");
		const invokeCommand = vi.fn().mockResolvedValue(projection({ ...receipt, resumeFromPreference }));
		const result = await createDureAgentRuntimeClient({ invokeCommand }).inspect(target.agentId);
		expect("resumeFromPreference" in result ? result.resumeFromPreference : undefined).toBe(
			resumeFromPreference === "ask" ? undefined : resumeFromPreference,
		);
	}
});
