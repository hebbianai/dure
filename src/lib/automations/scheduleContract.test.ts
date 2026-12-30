import { describe, expect, it } from "vitest";
import {
	automaticPauseText,
	foldSkippedRuns,
	isScheduleDraftValid,
	lastBlocker,
	newScheduleDraft,
	occurrenceStatus,
	parseOccurrence,
	parseSchedule,
	SCHEDULE_PROVIDERS,
	saysWhyNotStarted,
	scheduleDraft,
	scheduleErrorMessage,
	withoutReport,
	withScheduleInteractionPreference,
} from "@/lib/automations/scheduleContract";
import { currentLang, setLang, t } from "@/lib/i18n";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";

const schedule = {
	schemaVersion: 1,
	scheduleId: "daily",
	revision: 3,
	name: "Daily review",
	enabled: true,
	expression: "0 9 * * 1-5",
	timezone: "UTC",
	createdAtMs: 1,
	updatedAtMs: 2,
	runTemplate: {
		projectId: "dure",
		providerId: "claude",
		prompt: "Review",
		model: "opus",
		effort: "high",
		permissionMode: "default",
		executionProfile: {
			kind: "credential_reference",
			reference_id: "cred_work",
			credential_generation: "g1",
		},
		worktree: { kind: "dedicated", baseCommitSha: "a".repeat(40) },
	},
};
const occurrence = {
	schemaVersion: 2,
	scheduleId: "daily",
	scheduleRevision: 3,
	trigger: { kind: "manual" },
	idempotencyKey: "run-1",
	launchState: "started",
	operationId: "op-1",
	createdAtMs: 1,
	updatedAtMs: 2,
};

/** The draft of a schedule that starts an agent, to read its template. */
function startDraft(value: unknown) {
	const draft = scheduleDraft(parseSchedule(value));
	if (!draft.runTemplate) throw new Error("the schedule starts no agent");
	return draft;
}

describe("schedule contracts", () => {
	it("uses the recorded blocker even when the runtime could not be read", () => {
		const run = { ...occurrence, trigger: { kind: "scheduled", scheduledForMs: 0 } };
		for (const [blockedReason, key] of [
			["no_turn", "automations.blocked.noTurn"],
			["sign_in", "automations.blocked.signIn"],
			["usage_limit", "work.conversations.failed.usageLimit"],
			["question", "automations.blocked.question"],
			["folder_trust", "automations.blocked.folderTrust"],
			["start_failed", "automations.startFailed"],
			["later_reason", "automations.blocked.unknown"],
		]) {
			expect(occurrenceStatus(parseOccurrence({ ...run, blockedReason }))).toBe(t(key));
			expect(t(key)).not.toBe(key);
		}
		const runtime = {
			state: "unavailable", observedAtMs: 2, errorCode: "schedule_runtime_not_native",
			conversation: { activity: "waiting", attention: "input_required" },
		};
		expect(occurrenceStatus(parseOccurrence({ ...run, runtime, blockedReason: "usage_limit" })))
			.toBe(t("work.conversations.failed.usageLimit"));
		runtime.conversation.attention = "approval_required";
		expect(occurrenceStatus(parseOccurrence({ ...run, runtime, blockedReason: "question" })))
			.toBe(t("agents.status.approvalRequired"));
		expect(occurrenceStatus(parseOccurrence(run))).toBe(t("automations.awaitingReport"));
		const refused = parseOccurrence({
			...run, launchState: "failed", errorCode: "agent_spawn_folder_not_trusted",
			blockedReason: "folder_trust",
		});
		expect(occurrenceStatus(refused)).toBe(t("automations.folderNotTrusted"));
		const login = parseOccurrence({ ...refused, errorCode: "login_failed", blockedReason: "sign_in" });
		expect(occurrenceStatus(login)).toBe(t("automations.blocked.signIn"));
		expect(saysWhyNotStarted(login)).toBe(true);
	});

	it.each(["started", "failed"])("describes a past folder hold after the launch %s", (launchState) => {
		const held = {
			...occurrence,
			blockedReason: "folder_trust",
			runtime: { state: "unavailable", observedAtMs: 2, errorCode: "agent_spawn_waiting_for_folder_trust" },
		};
		expect(occurrenceStatus(parseOccurrence({ ...held, launchState: "pending" })))
			.toBe(t("automations.folderWaits"));
		const run = parseOccurrence({
			...held, launchState, errorCode: launchState === "failed" ? "launch_error" : undefined,
		});
		expect(occurrenceStatus(run)).toContain(t("automations.blocked.folderTrust"));
		expect(occurrenceStatus(run)).not.toContain(t("automations.folderWaits"));
	});

	it("shows a sleeping agent instead of an old folder question", () => {
		const runtime = { state: "unavailable", observedAtMs: 2, errorCode: "schedule_runtime_sleeping" };
		const run = parseOccurrence({ ...occurrence, runtime, blockedReason: "folder_trust" });
		expect(occurrenceStatus(run)).toBe(t("automations.asleep"));
	});

	it("keeps the blocker when the turn failed on it or the agent stopped", () => {
		const read = (blockedReason: string, runtime: object) =>
			occurrenceStatus(parseOccurrence({ ...occurrence, blockedReason, runtime: { state: "unavailable", observedAtMs: 2, ...runtime } }));
		const failed = { errorCode: "schedule_runtime_not_native", conversation: { activity: "waiting", attention: "error", reasonCode: "usage_limit" } };
		expect(read("usage_limit", failed)).toBe(t("work.conversations.failed.usageLimit"));
		expect(read("sign_in", { errorCode: "schedule_runtime_sleeping" })).toBe(t("automations.blocked.signIn"));
	});

	it("promises no report of a blocked run unless its agent goes on", () => {
		const blocked = { ...occurrence, blockedReason: "sign_in" };
		expect(withoutReport(parseOccurrence(blocked))).toBe(t("automations.stoppedBeforeReport"));
		const runtime = {
			state: "unavailable", observedAtMs: 2, errorCode: "schedule_runtime_not_native",
			conversation: { activity: "working", attention: "none" },
		};
		expect(withoutReport(parseOccurrence({ ...blocked, runtime }))).toBe(t("automations.noReport"));
	});

	it("uses a live sign-in request and stops saying signed out when work resumes", () => {
		const runtime = {
			state: "unavailable", observedAtMs: 2, errorCode: "schedule_runtime_not_native",
			conversation: { activity: "waiting", attention: "error", reasonCode: "codex_app_server_credential_stale" },
		};
		const run = { ...occurrence, runtime, blockedReason: "sign_in" };
		expect(occurrenceStatus(parseOccurrence(run))).toBe(t("agents.status.signedOut"));
		const working = { ...runtime, conversation: { activity: "working", attention: "none" } };
		expect(occurrenceStatus(parseOccurrence({ ...run, runtime: working })))
			.toBe(t("automations.providerWorking"));
		const idle = { ...runtime, conversation: { activity: "waiting", attention: "none" } };
		expect(occurrenceStatus(parseOccurrence({ ...run, runtime: idle })))
			.toBe(t("automations.blocked.signIn"));
	});

	it("keeps the cause of a failed start when a blocker does not explain it", () => {
		const failed = { ...occurrence, launchState: "failed", errorCode: "launch_error" };
		for (const blockedReason of ["start_failed", "unknown", "later_reason"]) {
			expect(saysWhyNotStarted(parseOccurrence({ ...failed, blockedReason }))).toBe(false);
		}
	});

	it("drops malformed progress and keeps pause data out of the draft", () => {
		const paused = { ...schedule, enabled: false, autoPause: { reason: "sign_in", atMs: 1 } };
		expect(parseSchedule(paused).autoPause).toEqual(paused.autoPause);
		expect(startDraft(paused)).not.toHaveProperty("autoPause");
		for (const atMs of [-1, 0.5, "1", 9e15])
			expect(parseSchedule({ ...paused, autoPause: { reason: "question", atMs } }))
				.toEqual({ ...schedule, enabled: false });
		for (const reason of [42, null, "", "not a reason"]) {
			expect(parseSchedule({ ...paused, autoPause: { reason, atMs: 1 } }))
				.toEqual({ ...schedule, enabled: false });
			expect(parseOccurrence({ ...occurrence, blockedReason: reason })).toEqual(occurrence);
		}
		expect(parseSchedule({ ...paused, enabled: true })).toEqual(schedule);
		expect(parseOccurrence({ ...occurrence, agentId: "a", blockedReason: "sign_in" }))
			.toEqual({ ...occurrence, agentId: "a" });
	});

	it("folds the runs skipped behind one question into a line (#3460)", () => {
		const run = (idempotencyKey: string, errorCode?: string) =>
			parseOccurrence({
				...occurrence,
				idempotencyKey,
				...(errorCode ? { launchState: "failed", operationId: undefined, errorCode } : {}),
			});
		const skipped = (key: string) => run(key, "schedule_skipped_folder_question");
		const lines = foldSkippedRuns([
			skipped("5"), skipped("4"), run("3", "agent_spawn_folder_not_trusted"), skipped("2"), run("1"), run("0"),
		]);
		expect(lines.map((line) => line.map(({ idempotencyKey }) => idempotencyKey))).toEqual([
			["5", "4"], ["3"], ["2"], ["1"], ["0"],
		]);
	});

	it("projects live attention separately from launch and retained completion", () => {
		const session = {
			sessionId: "s1",
			workspaceId: "w1",
			providerId: "claude",
			runnerPrincipal: "p1",
			runnerInstance: "r1",
			channelEpoch: "1",
			hostInstanceId: "h1",
			terminalEpoch: "t1",
		};
		const runtime = {
			state: "observed",
			observedAtMs: 3,
			session,
			lifecycle: "running",
			activity: "waiting",
			attention: "input_required",
		};
		expect(occurrenceStatus(parseOccurrence({ ...occurrence, runtime }))).toBe(
			t("automations.inputRequired"),
		);
		expect(
			occurrenceStatus(
				parseOccurrence({
					...occurrence,
					runtime: { ...runtime, attention: "approval_required" },
				}),
			),
		).toBe(t("automations.approvalRequired"));
		expect(
			occurrenceStatus(
				parseOccurrence({
					...occurrence,
					runtime: {
						state: "unavailable",
						observedAtMs: 3,
						errorCode: "hmux_descriptor_unavailable",
					},
				}),
			),
		).toBe(t("automations.runtimeUnavailable"));
		expect(() =>
			parseOccurrence({
				...occurrence,
				runtime: { ...runtime, session: undefined },
			}),
		).toThrow();
		expect(() =>
			parseOccurrence({
				...occurrence,
				runtime: { ...runtime, attention: "done" },
			}),
		).toThrow();
	});
	it("says a run waits for the answer about its folder, or was not trusted (#3460)", () => {
		const queued = { ...occurrence, launchState: "pending" };
		const said = (patch: object) => occurrenceStatus(parseOccurrence({ ...queued, ...patch }));
		expect(said({})).toBe(t("automations.queued"));
		const unavailable = { state: "unavailable", observedAtMs: 3 };
		expect(said({ runtime: { ...unavailable, errorCode: "agent_spawn_waiting_for_folder_trust" } })).toBe(
			t("automations.folderWaits"),
		);
		expect(said({ launchState: "failed", errorCode: "schedule_skipped_folder_question" })).toBe(
			t("automations.folderSkipped"),
		);
		expect(said({ launchState: "failed", errorCode: "agent_spawn_folder_not_trusted" })).toBe(
			t("automations.folderNotTrusted"),
		);
	});
	it("defaults new schedules to Claude regardless of menu order", () => {
		SCHEDULE_PROVIDERS.reverse();
		try {
			expect(newScheduleDraft().runTemplate.providerId).toBe("claude");
		} finally {
			SCHEDULE_PROVIDERS.reverse();
		}
	});
	it("leaves new schedules on provider permission defaults and preserves explicit overrides", () => {
		const draft = newScheduleDraft();
		expect(draft.runTemplate.permissionMode).toBeUndefined();
		const runTemplate = { ...schedule.runTemplate };
		Reflect.deleteProperty(runTemplate, "permissionMode");
		expect(
			startDraft({ ...schedule, runTemplate }).runTemplate.permissionMode,
		).toBeUndefined();
		expect(startDraft(schedule).runTemplate.permissionMode).toBe("default");
	});
	it("accepts provider defaults and rejects invalid model or effort selections", () => {
		const draft = startDraft(schedule);
		expect(isScheduleDraftValid(draft)).toBe(true);
		draft.runTemplate.model = undefined;
		draft.runTemplate.effort = undefined;
		expect(isScheduleDraftValid(draft)).toBe(true);
		for (const selection of [{ model: "bad model" }, { effort: "x high" }]) {
			const runTemplate = { ...draft.runTemplate, ...selection };
			expect(isScheduleDraftValid({ ...draft, runTemplate })).toBe(false);
			expect(() => parseSchedule({ ...schedule, runTemplate })).toThrow();
		}
	});
	it("keeps account and base commit bindings when editing a name or pausing", () => {
		const parsed = parseSchedule(schedule);
		const draft = scheduleDraft(parsed);
		draft.name = "Weekly review";
		draft.enabled = false;
		expect(draft.runTemplate).toEqual(schedule.runTemplate);
		expect(parsed.name).toBe("Daily review");
		expect(draft).not.toHaveProperty("revision");
	});
	it("rejects malformed execution identity before an edit can drop it", () => {
		expect(() =>
			parseSchedule({
				...schedule,
				runTemplate: {
					...schedule.runTemplate,
					executionProfile: { kind: "unknown" },
				},
			}),
		).toThrow();
		expect(() => parseSchedule({ ...schedule, revision: 0 })).toThrow();
	});
	it("keeps launch acknowledgement distinct from receiving a report", () => {
		expect(occurrenceStatus(parseOccurrence(occurrence))).toBe(
			t("automations.awaitingReport"),
		);
		const completed = parseOccurrence({
			...occurrence,
			run: {
				runId: "run-1",
				taskId: "task-1",
				dispatchId: "dispatch-1",
				generation: 1,
				workspaceId: "workspace-1",
				completed: true,
			},
		});
		expect(occurrenceStatus(completed)).toBe(t("automations.reportReceived"));
		expect(() =>
			parseOccurrence({ ...occurrence, operationId: undefined }),
		).toThrow();
	});
	it("formats project_accounts automatic pause sentence with account and project names (#4643)", () => {
		expect(
			automaticPauseText("project_accounts", "5m ago", {
				account: "Personal",
				project: "Client App",
			}),
		).toBe(
			t("automations.autoPause", {
				time: "5m ago",
				last: t("automations.autoPause.projectAccounts", {
					account: "Personal",
					project: "Client App",
				}),
			}),
		);
		expect(lastBlocker("project_accounts")).toBe(
			t("automations.autoPause.row.projectAccounts"),
		);
	});
});

it("preserves explicit project-root schedules and rejects Git options on that policy", () => {
	const plain = {
		...schedule,
		runTemplate: {
			...schedule.runTemplate,
			worktree: { kind: "project_root" },
		},
	};
	expect(startDraft(plain).runTemplate.worktree).toEqual({
		kind: "project_root",
	});
	expect(newScheduleDraft().runTemplate.worktree).toBeUndefined();
	expect(() =>
		parseSchedule({
			...plain,
			runTemplate: {
				...plain.runTemplate,
				worktree: { kind: "project_root", baseCommitSha: "a".repeat(40) },
			},
		}),
	).toThrow();
});

it("names a chat-runtime run's conversation state and a sleeping or stopped run", () => {
	const chat = (conversation: Record<string, unknown> | undefined) =>
		occurrenceStatus(
			parseOccurrence({
				...occurrence,
				runtime: {
					state: "unavailable",
					observedAtMs: 3,
					errorCode: "schedule_runtime_not_native",
					...(conversation ? { conversation } : {}),
				},
			}),
		);
	expect(chat({ activity: "working", attention: "none" })).toBe(
		t("automations.providerWorking"),
	);
	expect(chat({ activity: "waiting", attention: "none" })).toBe(
		t("automations.chatIdle"),
	);
	expect(chat({ activity: "waiting", attention: "input_required" })).toBe(
		t("automations.inputRequired"),
	);
	expect(chat({ activity: "working", attention: "approval_required" })).toBe(
		t("automations.approvalRequired"),
	);
	expect(chat({ activity: "waiting", attention: "error" })).toBe(
		t("automations.turnFailed"),
	);
	// An error beside the own login its queued prompt waits on is a sign-in
	// (#2662), Claude's code included; a code this app doesn't know reads as
	// before.
	for (const reasonCode of [
		"codex_app_server_credential_stale",
		"claude_conversation_credential_unavailable",
	])
		expect(chat({ activity: "waiting", attention: "error", reasonCode })).toBe(
			t("automations.signedOut"),
		);
	// Every release before this one had no words for it.
	expect(t("automations.signedOut")).not.toBe("automations.signedOut");
	for (const reasonCode of ["provider_login_v9", 7, null])
		expect(chat({ activity: "waiting", attention: "error", reasonCode })).toBe(
			t("automations.turnFailed"),
		);
	// A backend that predates chat status keeps the generic text.
	expect(chat(undefined)).toBe(t("automations.runtimeUnavailable"));
	expect(() => chat({ activity: "done", attention: "none" })).toThrow();
	for (const [errorCode, key] of [
		["schedule_runtime_sleeping", "automations.asleep"],
		["schedule_runtime_stopped", "automations.stopped"],
		// Named for a prompt that waits; a run reads it as before.
		["schedule_runtime_repair_required", "automations.runtimeUnavailable"],
	]) {
		expect(
			occurrenceStatus(
				parseOccurrence({
					...occurrence,
					runtime: { state: "unavailable", observedAtMs: 3, errorCode },
				}),
			),
		).toBe(t(key));
	}
});

it("records Terminal from Default agent pane on save and clears it under Chat", () => {
	const draft = startDraft(schedule);
	const terminal = withScheduleInteractionPreference(draft, "native_cli");
	expect(terminal.runTemplate.interactionPreference).toBe("native_cli");
	expect(parseSchedule({ ...schedule, runTemplate: terminal.runTemplate }))
		.toBeTruthy();
	const chat = withScheduleInteractionPreference(terminal, undefined);
	expect(chat.runTemplate).not.toHaveProperty("interactionPreference");
	expect(chat.runTemplate).toEqual(schedule.runTemplate);
	expect(() =>
		parseSchedule({
			...schedule,
			runTemplate: {
				...schedule.runTemplate,
				interactionPreference: "structured_protocol",
			},
		}),
	).toThrow();
});

describe("a schedule that sends its prompt to an agent that exists (#3508)", () => {
	const agentPrompt = { agentId: "agent-1", prompt: "How is it going?" };
	const sends = { ...schedule, runTemplate: undefined, agentPrompt };
	const prompt = { ...occurrence, agentId: "agent-1" };
	const parsed = (patch: object) => parseOccurrence({ ...prompt, ...patch });
	const waits = { launchState: "pending", operationId: undefined };
	const notSent = (errorCode: string) =>
		parsed({ launchState: "failed", operationId: undefined, errorCode });

	it("is read with its agent and prompt, never with a template beside them", () => {
		expect(parseSchedule(sends).agentPrompt).toEqual(agentPrompt);
		expect(() => parseSchedule({ ...schedule, agentPrompt })).toThrow();
		expect(() => parseSchedule({ ...sends, agentPrompt: undefined })).toThrow();
		for (const part of ["agentId", "prompt"])
			expect(() =>
				parseSchedule({ ...sends, agentPrompt: { ...agentPrompt, [part]: "" } }),
			).toThrow();
	});

	it("keeps its agent through an edit, needs a prompt and records no pane choice", () => {
		const draft = scheduleDraft(parseSchedule(sends));
		expect(draft).toEqual({
			name: "Daily review",
			enabled: true,
			expression: "0 9 * * 1-5",
			timezone: "UTC",
			agentPrompt,
		});
		expect(isScheduleDraftValid(draft)).toBe(true);
		if (!draft.agentPrompt) throw new Error("the schedule sends no prompt");
		expect(
			isScheduleDraftValid({ ...draft, agentPrompt: { ...agentPrompt, prompt: " " } }),
		).toBe(false);
		// The Default agent pane choice is for the agents a schedule starts.
		expect(withScheduleInteractionPreference(draft, "native_cli")).toBe(draft);
	});

	it("says where each prompt stands, with words for every way it waits or is not sent", () => {
		const said = (patch: object) => occurrenceStatus(parsed(patch));
		const text = (key: string) => {
			expect(t(key)).not.toBe(key);
			return t(key);
		};
		expect(said({})).toBe(text("automations.agentPrompt.sent"));
		expect(said(waits)).toBe(text("automations.agentPrompt.waiting"));
		const chat = (conversation: object) => ({
			...waits,
			runtime: {
				state: "unavailable",
				observedAtMs: 3,
				errorCode: "schedule_runtime_not_native",
				conversation,
			},
		});
		for (const [conversation, reason] of [
			[{ activity: "working", attention: "none" }, "working"],
			[{ activity: "waiting", attention: "input_required" }, "question"],
			[{ activity: "waiting", attention: "approval_required" }, "approval"],
			[{ activity: "waiting", attention: "error" }, "stopped"],
			[
				{
					activity: "waiting",
					attention: "error",
					reasonCode: "claude_conversation_credential_unavailable",
				},
				"signedOut",
			],
		] as const)
			expect(said(chat(conversation))).toBe(
				text(`automations.agentPrompt.waits.${reason}`),
			);
		// An agent in a terminal, as its session stands.
		const terminal = (patch: object) => ({
			...waits,
			runtime: {
				state: "observed",
				observedAtMs: 3,
				session: {
					sessionId: "s1",
					workspaceId: "w1",
					providerId: "claude",
					runnerPrincipal: "p1",
					runnerInstance: "r1",
					channelEpoch: "1",
					hostInstanceId: "h1",
					terminalEpoch: "t1",
				},
				lifecycle: "running",
				activity: "waiting",
				attention: "none",
				...patch,
			},
		});
		for (const [patch, reason] of [
			[{ activity: "working" }, "working"],
			[{ attention: "input_required" }, "question"],
			[{ attention: "approval_required" }, "approval"],
			[{ attention: "error" }, "stopped"],
			[{ lifecycle: "starting" }, "starting"],
			[{ lifecycle: "exited" }, "sessionEnded"],
		] as const)
			expect(said(terminal(patch))).toBe(
				text(`automations.agentPrompt.waits.${reason}`),
			);
		expect(said({ ...waits, runtime: {
			state: "unavailable", observedAtMs: 3, errorCode: "antigravity_first_setup_open",
		} })).toBe(text("ipc.dureRun.antigravitySchedule"));
		const asleep = { state: "unavailable", observedAtMs: 3, errorCode: "schedule_runtime_sleeping" };
		expect(said({ ...waits, runtime: asleep })).toBe(
			text("automations.agentPrompt.waits.asleep"),
		);
		// Only a prompt has these: its agent sleeps on at a usage limit, or its
		// start failed, on its own login or on something else.
		const parked = { ...asleep, errorCode: "schedule_runtime_repair_required" };
		for (const [runtime, reason] of [
			[{ ...asleep, limitResetsAtMs: 9 }, "loginAtLimit"],
			[{ ...asleep, limitResetsAtMs: "soon" }, "asleep"],
			[parked, "couldNotStart"],
			[{ ...parked, signedOut: true }, "signedOut"],
		] as const)
			expect(said({ ...waits, runtime })).toBe(
				text(`automations.agentPrompt.waits.${reason}`),
			);
		// An agent at rest whose prompt the next tick hands over.
		expect(said(chat({ activity: "waiting", attention: "none" }))).toBe(
			t("automations.agentPrompt.waiting"),
		);
		for (const [errorCode, reason] of [
			["schedule_prompt_merged", "merged"],
			["schedule_prompt_withdrawn", "withdrawn"],
			["schedule_prompt_outdated", "outdated"],
			["schedule_agent_ended", "agentEnded"],
			["schedule_agent_not_found", "agentNotFound"],
		]) {
			expect(occurrenceStatus(notSent(errorCode))).toBe(
				text(`automations.agentPrompt.${reason}`),
			);
			expect(saysWhyNotStarted(notSent(errorCode))).toBe(true);
		}
		const unconfirmed = notSent("agent_conversation_turn_unconfirmed");
		expect(occurrenceStatus(unconfirmed)).toBe(t("ipc.agentConversation.deliveryUnconfirmed"));
		expect(saysWhyNotStarted(unconfirmed)).toBe(true);
		// A reason this app has no words for stays visible as its code.
		expect(occurrenceStatus(notSent("schedule_prompt_new"))).toBe(
			text("automations.agentPrompt.notSent"),
		);
		expect(saysWhyNotStarted(notSent("schedule_prompt_new"))).toBe(false);
		// A run's reasons are not a prompt's, nor a prompt's a run's.
		expect(saysWhyNotStarted(notSent("agent_spawn_folder_not_trusted"))).toBe(false);
		expect(
			saysWhyNotStarted(
				parseOccurrence({
					...occurrence,
					launchState: "failed",
					operationId: undefined,
					errorCode: "schedule_prompt_merged",
				}),
			),
		).toBe(false);
	});

	it("says in place of a report where the answer is, or what the prompt waits for", () => {
		expect(withoutReport(parsed({}))).toBe(t("automations.agentPrompt.answersThere"));
		expect(withoutReport(parsed(waits))).toBe(t("automations.agentPrompt.waitsHelp"));
		expect(withoutReport(notSent("schedule_prompt_merged"))).toBeUndefined();
		expect(withoutReport(parseOccurrence(occurrence))).toBe(t("automations.noReport"));
		expect(() => parsed({ agentId: "" })).toThrow();
	});

	it("says in words why it can't be turned on again while its agent is gone", () => {
		const refused = (code: string) =>
			new DureBackendRequestError(code, code, { kind: "contract" });
		for (const code of ["schedule_agent_ended", "schedule_agent_not_found"])
			expect(scheduleErrorMessage(refused(code))).toBe(
				t("automations.agentPrompt.notChanged"),
			);
		expect(scheduleErrorMessage(refused("schedule_revision_conflict"))).toBe(
			t("automations.conflict"),
		);
		// Any other refusal keeps what the backend said.
		expect(scheduleErrorMessage(refused("schedule_request_invalid"))).toBe(
			"schedule_request_invalid",
		);
	});
});

it("explains an Antigravity setup refusal in a scheduled run", () => {
	const failed = parseOccurrence({ ...occurrence, launchState: "failed", operationId: undefined,
		errorCode: "antigravity_first_setup_open" });
	expect(saysWhyNotStarted(failed)).toBe(true);
	expect(occurrenceStatus(failed)).toContain("Antigravity");
});

it("keeps pausedByRemoval on disabled schedules and strips invalid or enabled values", () => {
	const paused = parseSchedule({
		...schedule,
		enabled: false,
		pausedByRemoval: true,
	});
	expect(paused.pausedByRemoval).toBe(true);
	expect(
		parseSchedule({ ...schedule, enabled: true, pausedByRemoval: true })
			.pausedByRemoval,
	).toBeUndefined();
	expect(
		parseSchedule({ ...schedule, enabled: false, pausedByRemoval: "yes" })
			.pausedByRemoval,
	).toBeUndefined();
	expect(
		parseSchedule({ ...schedule, enabled: false, pausedByRemoval: false })
			.pausedByRemoval,
	).toBeUndefined();
	expect(
		parseSchedule({
			...schedule,
			enabled: false,
			autoPause: { reason: "usage_limit", atMs: 1 },
			pausedByRemoval: true,
		}).pausedByRemoval,
	).toBeUndefined();
});

it("keeps a shutdown schedule editable and explains its failed occurrence", () => {
	const draft = startDraft({ ...schedule, runTemplate: { ...schedule.runTemplate, providerId: "codebuff" } });
	expect(draft.runTemplate?.providerId).toBe("codebuff");
	const failed = parseOccurrence({ ...occurrence, launchState: "failed", errorCode: "provider_service_ended.codebuff" });
	const previous = currentLang();
	try {
		setLang("en");
		expect(occurrenceStatus(failed)).toBe("Codebuff shut down on December 1, 2026. Choose another agent.");
		expect(saysWhyNotStarted(failed)).toBe(true);
	} finally {
		setLang(previous);
	}
});

it("explains an unsupported model at save time and on an old schedule", () => {
	const code = "model_selection_unsupported";
	const refused = new DureBackendRequestError(code, code, { kind: "contract" });
	const failed = parseOccurrence({
		...occurrence, launchState: "failed", operationId: undefined, errorCode: code,
	});
	const sentence = t("agents.startFailure.modelUnsupported");
	expect(scheduleErrorMessage(refused)).toBe(sentence);
	expect(saysWhyNotStarted(failed)).toBe(true);
	expect(occurrenceStatus(failed)).toContain(sentence);
});

it("names the keep that blocked a schedule", () => {
	const run = parseOccurrence({
		...occurrence,
		launchState: "failed",
		errorCode: "project_accounts_not_allowed",
		blockedReason: "project_accounts",
		accountKeep: { account: "Work", keptFor: ["notes"] },
	});
	expect(occurrenceStatus(run)).toBe(
		t("settings.accountKeep.refusal", { account: "Work", projects: "notes" }),
	);
	expect(
		occurrenceStatus({ ...run, accountKeep: { account: "default", keptFor: ["notes"] } }),
	).toBe(
		t("settings.accountKeep.refusal", {
			account: t("agents.account.defaultCli"),
			projects: "notes",
		}),
	);
});
