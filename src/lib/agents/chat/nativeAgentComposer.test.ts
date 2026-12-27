import { describe, expect, it } from "vitest";
import {
	nativeAgentChatComposerReason,
	nativeAgentChatComposerState,
	nativeAgentChatRest,
} from "@/lib/agents/chat/nativeAgentComposer";
import { t } from "@/lib/i18n";

const idles = (at: Parameters<typeof nativeAgentChatRest>[0]) =>
	nativeAgentChatRest(at).idle;

describe("native conversation composer", () => {
	const idle = {
		lifecycle: "running",
		activity: "waiting",
		attention: "none",
	} as const;
	const busy = { ...idle, activity: "working" } as const;
	it("is ready only at an idle prompt with no attention", () => {
		expect(idles({ runtime: idle, state: "waiting" })).toBe(true);
		for (const [runtime, state] of [
			[undefined, "waiting"],
			[{ ...idle, lifecycle: "exited" }, "waiting"],
			[{ ...idle, attention: "approval_required" }, "waiting"],
			[busy, "working"],
			[idle, "blocked"],
		] as const) {
			expect(idles({ runtime, state })).toBe(false);
		}
		expect(
			nativeAgentChatComposerState({
				runtime: idle,
				state: "waiting",
				sending: false,
				pending: [],
			}),
		).toEqual({ kind: "ready" });
	});

	it("names Claude's one-time Code Mode question where it closes the composer", () => {
		const state = nativeAgentChatComposerState({
			runtime: {
				...idle,
				attention: "input_required",
				inputReason: "first_run_prompt",
			},
			state: "input",
			sending: false,
			pending: [],
		});
		expect(state).toEqual({ kind: "disabled", reason: "codeMode" });
		expect(nativeAgentChatComposerReason(state)?.text).toBe(
			t("agents.row.terminalWait.codeMode"),
		);
	});

	it("says that an agent held at its start has not started", () => {
		const state = nativeAgentChatComposerState({
			runtime: {
				...idle,
				attention: "input_required",
				inputReason: "start_held",
			},
			state: "input",
			sending: false,
			pending: [],
		});
		expect(state).toEqual({ kind: "disabled", reason: "startHeld" });
		expect(nativeAgentChatComposerReason(state)?.text).toBe(
			t("agents.row.terminalWait.start"),
		);
	});

	it("stays open after a turn that ended on a provider error, as the Host admits it", () => {
		// An API or network error, an overload or a limit ended the turn: the
		// provider is back at its own prompt, so a message continues it.
		const failed = {
			runtime: { ...idle, attention: "error" },
			state: "error",
			sending: false,
			pending: [],
		} as const;
		expect(nativeAgentChatComposerState(failed)).toEqual({ kind: "ready" });
		expect(nativeAgentChatComposerReason({ kind: "ready" })).toBeNull();
		expect(idles(failed)).toBe(true);
		// A sent prompt still waits to be seen, and a send in flight still
		// holds the next one.
		expect(nativeAgentChatComposerState({ ...failed, pending: [{}] })).toEqual({
			kind: "disabled",
			reason: "pending",
		});
		expect(nativeAgentChatComposerState({ ...failed, sending: true })).toEqual({
			kind: "disabled",
			reason: "sending",
		});
		// A dialog the program opened since would take the text as its answer.
		expect(
			nativeAgentChatComposerState({
				...failed,
				runtime: { ...failed.runtime, programStatus: { state: "blocked" } },
			}),
		).toEqual({ kind: "disabled", reason: "attention" });
		// Waits that take typed text as their answer or hold the keys still
		// close it, with the reasons they show.
		for (const [attention, state, requestAnswersHere, reason] of [
			["approval_required", "blocked", true, "request"],
			["input_required", "input", true, "request"],
			["approval_required", "blocked", false, "attention"],
			["input_required", "input", false, "attention"],
			["input_required", "signedOut", false, "attention"],
		] as const) {
			expect(
				nativeAgentChatComposerState({
					...failed,
					runtime: { ...idle, attention },
					state,
					requestAnswersHere,
				}),
			).toEqual({ kind: "disabled", reason });
		}
	});

	it("takes a message while the agent works when its provider's prompt queues typed input", () => {
		const working = {
			runtime: { ...busy, programStatus: { state: "working" } },
			state: "working",
			sending: false,
			inputWhileWorking: "accepted",
		} as const;
		// It goes in during the turn, so it shows queued until taken up.
		expect(nativeAgentChatComposerState({ ...working, pending: [] })).toEqual({
			kind: "ready",
			whileWorking: true,
		});
		// Only the program's own word opens Send during a working turn: a
		// program that reports nothing may be showing a dialog.
		expect(
			nativeAgentChatComposerState({
				...working,
				runtime: busy,
				pending: [],
			}),
		).toEqual({ kind: "disabled", reason: "unreported" });
		// After an Escape interrupt, the Host keeps activity at working while
		// the program reports itself at rest; Send opens as a new prompt (#1727).
		for (const programStatus of [
			{ state: "idle" },
			{ state: "done" },
			{ state: "error" },
		] as const) {
			for (const inputWhileWorking of [
				"accepted",
				"host_predates",
				"idle_only",
			] as const) {
				expect(
					nativeAgentChatComposerState({
						...working,
						runtime: { ...busy, programStatus },
						inputWhileWorking,
						pending: [],
					}),
				).toEqual({ kind: "ready" });
			}
			expect(
				nativeAgentChatRest({
					runtime: { ...busy, programStatus, turnCompletedCount: "4" },
					state: "working",
				}),
			).toEqual({ idle: true, turnCompletedCount: "4" });
		}
		// The provider queues each message after the ones before it, so
		// messages the agent has not taken up hold nothing: not one sent at the
		// idle prompt that it now works on, and not those queued since.
		for (const pending of [
			[{}],
			[{ whileWorking: true }],
			[{}, { whileWorking: true }, { whileWorking: true }],
			[{ whileWorking: true, released: true }],
		]) {
			expect(nativeAgentChatComposerState({ ...working, pending })).toEqual({
				kind: "ready",
				whileWorking: true,
			});
		}
		// One that came back unconfirmed does: its draft is still in the box,
		// and it may stand in the terminal already. The alert says so.
		const held = nativeAgentChatComposerState({
			...working,
			pending: [
				{ whileWorking: true },
				{ whileWorking: true, unconfirmed: true },
			],
		});
		expect(held).toEqual({ kind: "disabled", reason: "unconfirmed" });
		expect(nativeAgentChatComposerReason(held)).toBeNull();
		// The Host owns queued turns (#2362): while the queued turn runs, the
		// Host keeps activity at working so the composer stays in whileWorking
		// mode and rest stays false; once the Host reports waiting, rest is
		// true and a new message is no longer queued.
		expect(
			nativeAgentChatRest({
				runtime: { ...working.runtime, turnCompletedCount: "4" },
				state: "working",
			}),
		).toEqual({ idle: false, turnCompletedCount: "4" });
		const over = { ...working, runtime: idle, state: "waiting" } as const;
		expect(
			nativeAgentChatComposerState({
				...over,
				pending: [{ whileWorking: true }],
			}),
		).toEqual({ kind: "ready" });
		expect(
			nativeAgentChatComposerState({
				...over,
				pending: [{ whileWorking: true }, {}],
			}),
		).toEqual({ kind: "disabled", reason: "pending" });
		// Even if the program briefly reports working after the Host settled
		// the turn, the Host's published state decides: no duplicate queue
		// state machine overrides it (#2362).
		for (const program of ["working", "done", "idle", "error"] as const) {
			expect(
				nativeAgentChatComposerState({
					...over,
					runtime: { ...idle, programStatus: { state: program } },
					pending: [],
				}),
			).toEqual({ kind: "ready" });
			expect(
				nativeAgentChatRest({
					runtime: {
						...idle,
						programStatus: { state: program },
						turnCompletedCount: "4",
					},
					state: "waiting",
				}),
			).toEqual({ idle: true, turnCompletedCount: "4" });
		}
		// Typed text and Enter would answer an approval: the card answers it.
		expect(
			nativeAgentChatComposerState({
				...working,
				runtime: { ...idle, attention: "approval_required" },
				state: "blocked",
				pending: [],
				requestAnswersHere: true,
			}),
		).toEqual({ kind: "disabled", reason: "request" });
		// A dialog the program reports open would take the text as its answer.
		expect(
			nativeAgentChatComposerState({
				...working,
				runtime: { ...busy, programStatus: { state: "blocked" } },
				pending: [],
			}),
		).toEqual({ kind: "disabled", reason: "attention" });
		expect(idles({ runtime: busy, state: "working" })).toBe(false);
	});

	/** A lead whose turn ended with child agents, shells, monitors or a
	 * scheduled wakeup still running reads working for hours. Its provider
	 * sits at its own prompt and the Host admits a message there as a new
	 * prompt, whatever the program last reported (#1203). */
	it("takes a message as a new prompt when only background work runs after the turn", () => {
		const background = {
			runtime: { ...busy, backgroundWork: true },
			state: "working",
			sending: false,
			pending: [],
		} as const;
		for (const inputWhileWorking of [
			"accepted",
			"host_predates",
			"idle_only",
		] as const) {
			for (const programStatus of [
				undefined,
				{ state: "done" },
				{ state: "idle" },
				{ state: "working" },
			] as const) {
				expect(
					nativeAgentChatComposerState({
						...background,
						runtime: { ...background.runtime, programStatus },
						inputWhileWorking,
					}),
				).toEqual({ kind: "ready" });
			}
		}
		// With only background work running after the turn ended, the Host
		// reports the turn over regardless of programStatus (#2362).
		for (const program of ["working", "done"] as const) {
			expect(
				nativeAgentChatRest({
					...background,
					runtime: { ...background.runtime, programStatus: { state: program } },
				}),
			).toMatchObject({ idle: true });
		}
		expect(
			nativeAgentChatComposerState({
				...background,
				runtime: {
					...background.runtime,
					programStatus: { state: "working" },
				},
				pending: [{ whileWorking: true }],
				inputWhileWorking: "accepted",
			}),
		).toEqual({ kind: "ready" });
		// A dialog or a wait for the person still holds it.
		expect(
			nativeAgentChatComposerState({
				...background,
				runtime: { ...background.runtime, programStatus: { state: "blocked" } },
			}),
		).toEqual({ kind: "disabled", reason: "attention" });
		expect(
			nativeAgentChatComposerState({
				...background,
				runtime: { ...idle, attention: "input_required", backgroundWork: true },
				state: "input",
			}),
		).toEqual({ kind: "disabled", reason: "attention" });
		// A sent prompt still waits to be seen.
		expect(
			nativeAgentChatComposerState({ ...background, pending: [{}] }),
		).toEqual({ kind: "disabled", reason: "pending" });
	});

	it("says which of the agent's own facts keeps Send closed during a turn", () => {
		const turn = {
			runtime: { ...busy, programStatus: { state: "working" } },
			state: "working",
			sending: false,
			pending: [],
		} as const;
		const reasons = Object.fromEntries(
			(["accepted", "host_predates", "idle_only"] as const).map((input) => [
				input,
				nativeAgentChatComposerState({ ...turn, inputWhileWorking: input }),
			]),
		);
		expect(reasons).toEqual({
			accepted: { kind: "ready", whileWorking: true },
			// The provider would take it; a Host on the current build would too.
			host_predates: { kind: "disabled", reason: "hostOutdated" },
			idle_only: { kind: "disabled", reason: "working" },
		});
		// Only the Host that predates the capability has a remedy to offer.
		expect(nativeAgentChatComposerReason(reasons.host_predates)).toEqual({
			text: t("agents.nativeChat.reason.hostOutdated"),
			remedy: "rehost",
		});
		expect(nativeAgentChatComposerReason(reasons.idle_only)).toEqual({
			text: t("agents.nativeChat.reason.working"),
		});
		// Attention and a sent prompt still come first; at an idle prompt the
		// Host's age changes nothing.
		for (const inputWhileWorking of ["host_predates", "idle_only"] as const) {
			expect(
				nativeAgentChatComposerState({
					...turn,
					inputWhileWorking,
					runtime: { ...idle, programStatus: { state: "blocked" } },
				}),
			).toEqual({ kind: "disabled", reason: "attention" });
			expect(
				nativeAgentChatComposerState({
					...turn,
					inputWhileWorking,
					runtime: idle,
					state: "waiting",
				}),
			).toEqual({ kind: "ready" });
		}
		expect(nativeAgentChatComposerState({ ...turn, sending: true })).toEqual({
			kind: "disabled",
			reason: "sending",
		});
	});

	it.each([
		[{ runtime: undefined, state: "waiting" }, "unavailable"],
		[
			{ runtime: { ...idle, lifecycle: "exited" }, state: "waiting" },
			"unavailable",
		],
		[{ state: "waiting", sending: true }, "sending"],
		[
			{
				runtime: { ...idle, attention: "approval_required" },
				state: "blocked",
			},
			"attention",
		],
		[
			{
				runtime: { ...idle, attention: "approval_required" },
				state: "blocked",
				requestAnswersHere: true,
			},
			"request",
		],
		[
			{
				runtime: { ...idle, programStatus: { state: "blocked" } },
				state: "waiting",
			},
			"attention",
		],
		[{ state: "input" }, "attention"],
		[
			{
				runtime: {
					...idle,
					attention: "error",
					programStatus: { state: "blocked" },
				},
				state: "error",
			},
			"attention",
		],
		[{ runtime: busy, state: "working" }, "working"],
		[{ runtime: busy, state: "working", pending: [{}] }, "working"],
		[{ state: "waiting", pending: [{}] }, "pending"],
		[{ state: "unknown" }, "unavailable"],
		[{ state: "connecting" }, "unavailable"],
	] as const)("explains a closed composer (%o → %s)", (input, reason) => {
		const state = nativeAgentChatComposerState({
			runtime: "runtime" in input ? input.runtime : idle,
			state: input.state,
			sending: "sending" in input ? input.sending : false,
			pending: "pending" in input ? input.pending : [],
			requestAnswersHere:
				"requestAnswersHere" in input ? input.requestAnswersHere : false,
		});
		expect(state).toEqual({ kind: "disabled", reason });
		expect(nativeAgentChatComposerReason(state)).toEqual({
			text: t(`agents.nativeChat.reason.${reason}`),
		});
	});

	it("names the usage limit instead of sending the person to the terminal while a matched limit dialog holds the prompt", () => {
		const dialogRuntime = {
			...idle,
			attention: "input_required" as const,
			inputReason: "terminal_dialog" as const,
			terminalEpoch: "epoch-1",
			attentionId: "att-1",
			attentionSinceUnixMs: 1_700_000_000_000,
		};
		const matched = nativeAgentChatComposerState({
			runtime: dialogRuntime,
			state: "input",
			sending: false,
			pending: [],
			limitReached: { terminalEpoch: "epoch-1", attentionId: "att-1" },
		});
		expect(matched).toEqual({ kind: "disabled", reason: "usageLimit" });
		expect(nativeAgentChatComposerReason(matched)).toEqual({
			text: t("agents.chat.turnFailure.usageLimit"),
		});

		const stale = nativeAgentChatComposerState({
			runtime: dialogRuntime,
			state: "input",
			sending: false,
			pending: [],
			limitReached: { terminalEpoch: "epoch-1", attentionId: "att-old" },
		});
		expect(stale).toEqual({ kind: "disabled", reason: "attention" });
		expect(nativeAgentChatComposerReason(stale)).toEqual({
			text: t("agents.nativeChat.reason.attention"),
		});
	});
});
