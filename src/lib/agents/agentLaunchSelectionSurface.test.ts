import { describe, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import { checkForAppUpdatesInSettings } from "@/lib/platform/updater";
import { codexModelCatalog } from "@/test/providerModelCatalogFixtures";
import {
	type AgentLaunchSelectionCommand,
	agentLaunchSelectionCommandRunner,
	agentLaunchSelectionPresentation,
	nextTurnPresentation,
	parseAgentLaunchSelectionCommand,
	parseAgentLaunchSelectionPresentation,
} from "./agentLaunchSelectionSurface";
import type { AgentRuntimeLaunchSelectionView } from "./agentRuntimeLaunchSelection";
import { agentRuntimeSettingActions } from "./agentRuntimeSettingActions";

vi.mock("@/lib/platform/updater", async (orig) => ({
	...(await orig<object>()),
	checkForAppUpdatesInSettings: vi.fn(),
}));

function launchView(
	patch: Partial<AgentRuntimeLaunchSelectionView> = {},
): AgentRuntimeLaunchSelectionView {
	return {
		ownerKey: "fixture-runtime",
		paneId: "agent:agent-1",
		loaded: true,
		hydrationError: false,
		model: "gpt-5.6-sol",
		effort: "high",
		permissionMode: "skip_permissions",
		switching: false,
		error: null,
		switchSelection: vi.fn(async () => ({ outcome: "applied" as const })),
		retryHydration: vi.fn(),
		dismissError: vi.fn(),
		...patch,
	};
}

function presentationOf(launch: AgentRuntimeLaunchSelectionView) {
	const settings = agentRuntimeSettingActions({
		provider: "codex",
		launch,
		models: codexModelCatalog,
		observedModel: null,
		busy: false,
	});
	return agentLaunchSelectionPresentation({
		launch,
		settings,
		observedModel: null,
		catalog: { offered: true, status: "idle" },
	});
}

describe("launch selection presentation", () => {
	it("shares the running login’s quota groups across windows and rejects malformed balances", () => {
		const base = presentationOf(launchView({ model: null }));
		const row = { quotaGroup: "North", label: "North models", usage: { accountName: "Home", leftPercent: 72 } };
		const modelQuotas = [row, { quotaGroup: "South", usage: { accountName: "Home", fullUntilMs: 123456 } }];
		expect(parseAgentLaunchSelectionPresentation({ ...base, modelQuotas })?.modelQuotas).toEqual(modelQuotas);
		expect(parseAgentLaunchSelectionPresentation({ ...base, modelQuotas: [row, row] })).toBeUndefined();
		expect(parseAgentLaunchSelectionPresentation({ ...base, modelQuotas: [
			{ ...row, usage: { ...row.usage, leftPercent: 101 } },
		] })).toBeUndefined();
	});

	it("ignores the resolved model sent by an older window’s menu", () => {
		const presentation = presentationOf(launchView({ model: "opus" }));
		const catalog = { ...presentation.catalog, resolvedModel: "claude-opus-5-5[1m]" };
		expect(
			parseAgentLaunchSelectionPresentation({ ...presentation, catalog })?.catalog,
		).toEqual(presentation.catalog);
	});

	it("preserves catalog failure reason and custom model entry flag across windows and rejects malformed ones", () => {
		const base = presentationOf(launchView({ model: null }));
		const unsupported = {
			...base,
			catalog: {
				offered: true,
				status: "failed" as const,
				provider: "grok" as const,
				failure: "version_unsupported" as const,
				allowCustomModel: true as const,
			},
		};
		expect(
			parseAgentLaunchSelectionPresentation(
				JSON.parse(JSON.stringify(unsupported)),
			)?.catalog,
		).toEqual(unsupported.catalog);

		const signedOut = {
			...base,
			catalog: {
				offered: true,
				status: "failed" as const,
				provider: "grok" as const,
				failure: "not_signed_in" as const,
				allowSignIn: true as const,
				signInAccountId: "acc-1",
			},
		};
		expect(
			parseAgentLaunchSelectionPresentation(
				JSON.parse(JSON.stringify(signedOut)),
			)?.catalog,
		).toEqual(signedOut.catalog);

		expect(
			parseAgentLaunchSelectionPresentation({
				...base,
				catalog: { offered: true, status: "failed", failure: "unknown" },
			}),
		).toBeUndefined();
		expect(
			parseAgentLaunchSelectionPresentation({
				...base,
				catalog: { offered: true, status: "failed", provider: "unknown" },
			}),
		).toBeUndefined();
		expect(
			parseAgentLaunchSelectionPresentation({
				...base,
				catalog: { offered: true, status: "failed", allowCustomModel: false },
			}),
		).toBeUndefined();
		expect(
			parseAgentLaunchSelectionPresentation({
				...base,
				catalog: { offered: true, status: "failed", allowSignIn: false },
			}),
		).toBeUndefined();
	});

	it("carries the pane's selection, pending change and menus as plain data", () => {
		const presentation = presentationOf(
			launchView({
				error: "backend refused",
				errorMessage: "The switch failed.",
				pending: {
					requestId: "request-1",
					selection: {
						model: "gpt-5.6-sol",
						effort: "max",
						permissionMode: "default",
					},
				},
			}),
		);

		expect(presentation).toMatchObject({
			loaded: true,
			model: "gpt-5.6-sol",
			effort: "high",
			permissionMode: "skip_permissions",
			error: "backend refused",
			errorMessage: "The switch failed.",
			pending: {
				requestId: "request-1",
				selection: { effort: "max", permissionMode: "default" },
			},
			catalog: { offered: true, status: "idle" },
		});
		expect(presentation.modelOptions.map((option) => option.value)).toEqual(
			codexModelCatalog.map((model) => model.value),
		);
		expect(presentation.effortOptions.length).toBeGreaterThan(0);
		// Launch overrides are the pane's execution detail, not presentation.
		for (const option of presentation.permissionOptions) {
			expect(Object.keys(option).sort()).toEqual(
				option.tone ? ["label", "tone", "value"] : ["label", "value"],
			);
		}
		// What another window receives is exactly what the pane renders.
		expect(
			parseAgentLaunchSelectionPresentation(
				JSON.parse(JSON.stringify(presentation)),
			),
		).toEqual(presentation);
	});

	it("sends a model the Chat runtime can't run with the reason the pane shows", () => {
		const launch = launchView();
		const settings = agentRuntimeSettingActions({
			provider: "claude",
			launch,
			models: [
				{ ...codexModelCatalog[0], minimumRuntimeVersion: "2.1.290" },
				codexModelCatalog[1],
			],
			runtimeVersion: "2.1.234",
			observedModel: null,
			busy: false,
		});
		const presentation = agentLaunchSelectionPresentation({
			launch,
			settings,
			observedModel: null,
			catalog: { offered: true, status: "idle" },
		});
		expect(presentation.modelOptions[0].unavailableReason).toBe(
			settings.modelOptions[0].unavailableReason,
		);
		expect(presentation.modelOptions[0].unavailableReason).toBeTruthy();
		expect(presentation.modelOptions[1]).not.toHaveProperty("unavailableReason");
		expect(presentation.modelRuntimeNote).toBe(settings.modelRuntimeNote);
		expect(presentation.modelRuntimeNote).toBeTruthy();
		expect(
			parseAgentLaunchSelectionPresentation(
				JSON.parse(JSON.stringify(presentation)),
			),
		).toEqual(presentation);
		expect(
			parseAgentLaunchSelectionPresentation({
				...presentation,
				modelOptions: [{ value: "fable", label: "Fable", unavailableReason: 1 }],
			}),
		).toBeUndefined();
		expect(
			parseAgentLaunchSelectionPresentation({ ...presentation, modelRuntimeNote: 1 }),
		).toBeUndefined();
		expect(presentationOf(launchView())).not.toHaveProperty("modelRuntimeNote");
	});

	it("sends the model's used-up quota the pane shows, and refuses a malformed one", () => {
		const launch = launchView();
		const settings = agentRuntimeSettingActions({
			provider: "codex",
			launch,
			models: codexModelCatalog,
			observedModel: null,
			busy: false,
		});
		const note = "work is at its Gemini Models limit · resets in 2h 10m";
		const presentation = agentLaunchSelectionPresentation({
			launch,
			settings,
			observedModel: null,
			catalog: { offered: true, status: "idle" },
			modelQuotaNote: note,
		});
		expect(presentation.modelQuotaNote).toBe(note);
		expect(
			parseAgentLaunchSelectionPresentation(JSON.parse(JSON.stringify(presentation))),
		).toEqual(presentation);
		expect(
			parseAgentLaunchSelectionPresentation({ ...presentation, modelQuotaNote: 1 }),
		).toBeUndefined();
		expect(presentationOf(launchView())).not.toHaveProperty("modelQuotaNote");
	});

	it("names the pick a runtime that takes its next turn's settings has not yet run", () => {
		const observed = { model: "gpt-5.6-sol", effort: "low" };
		expect(nextTurnPresentation(launchView(), observed)).toEqual({
			modelWaiting: false,
			effortWaiting: true,
			state: "next_turn",
		});
		expect(
			nextTurnPresentation(launchView({ model: null, effort: null }), observed),
		).toEqual({ modelWaiting: false, effortWaiting: false, state: "next_turn" });
		expect(nextTurnPresentation(launchView(), null)).toBeUndefined();
		expect(
			nextTurnPresentation(launchView({ loaded: false }), observed),
		).toEqual({ modelWaiting: false, effortWaiting: false, state: "next_turn" });
		expect(
			nextTurnPresentation(launchView({ restartWaiting: true }), observed),
		).toBeUndefined();
	});

	it("tells a pick the running turn carries, one it didn't take, and one that waits", () => {
		const launch = launchView();
		const ran = { model: "gpt-5.6-sol", effort: "low" };
		const started = (effort: string, ended: boolean) => ({
			...ran,
			started: { model: "gpt-5.6-sol", effort, ended },
		});
		const state = (observed: Parameters<typeof nextTurnPresentation>[1]) =>
			nextTurnPresentation(launch, observed)?.state;

		expect(state(started("high", false))).toBe("this_turn");
		expect(state(started("high", true))).toBe("not_taken");
		// The newest pick decides: a turn that started with another value
		// says nothing of this one.
		expect(state(started("medium", false))).toBe("next_turn");
		expect(state(started("medium", true))).toBe("next_turn");
		expect(state(ran)).toBe("next_turn");
	});

	it("confirms Claude aliases and ultracode, marks mid-turn picks as next_step, and serializes appliesMidTurn (#2718)", () => {
		const claudeCatalog = [
			{
				value: "opus",
				resolvedModel: "claude-opus-5-6",
				displayName: "Opus",
				supportsEffort: true,
				supportedEffortLevels: ["low", "medium", "high", "xhigh", "max"],
			},
			{
				value: "sonnet",
				resolvedModel: "claude-sonnet-5-6",
				displayName: "Sonnet",
				supportsEffort: true,
				supportedEffortLevels: ["low", "medium", "high", "xhigh", "max"],
			},
		];
		const claudeLaunch = launchView({ model: "opus", effort: "ultracode" });
		// Resolved model + xhigh effort confirm alias + ultracode; idle omits appliesMidTurn.
		expect(
			nextTurnPresentation(
				claudeLaunch,
				{ model: "claude-opus-5-6", effort: "xhigh", inSession: true },
				{ provider: "claude", models: claudeCatalog, turnRunning: false },
			),
		).toEqual({
			modelWaiting: false,
			effortWaiting: false,
			state: "next_turn",
		});
		// Mid-turn pick keeps state "next_turn" (so older windows still parse the
		// presentation) and sets appliesMidTurn while the turn runs.
		expect(
			nextTurnPresentation(
				claudeLaunch,
				{ model: "claude-sonnet-5-6", effort: "low", inSession: true },
				{ provider: "claude", models: claudeCatalog, turnRunning: true },
			),
		).toEqual({
			modelWaiting: true,
			effortWaiting: true,
			state: "next_turn",
			appliesMidTurn: true,
		});
		// Clamped effort after a carrying turn ends reports not_taken.
		expect(
			nextTurnPresentation(
				launchView({ model: "opus", effort: "max" }),
				{
					model: "claude-opus-5-6",
					effort: "high",
					inSession: true,
					started: { model: "opus", effort: "max", ended: true },
				},
				{ provider: "claude", models: claudeCatalog, turnRunning: false },
			),
		).toEqual({
			modelWaiting: false,
			effortWaiting: true,
			state: "not_taken",
		});
		// Cross-window serialization round-trips appliesMidTurn with state "next_turn",
		// rejecting non-true flag and unknown state values.
		const settings = agentRuntimeSettingActions({
			provider: "claude",
			launch: claudeLaunch,
			models: claudeCatalog,
			observedModel: null,
			busy: false,
			turnRunning: true,
			takesTurnSettings: true,
		});
		const presentation = agentLaunchSelectionPresentation({
			launch: claudeLaunch,
			settings,
			observedModel: null,
			catalog: { offered: true, status: "idle", provider: "claude" },
			nextTurn: {
				modelWaiting: true,
				effortWaiting: false,
				state: "next_turn",
				appliesMidTurn: true,
			},
		});
		const sent = JSON.parse(JSON.stringify(presentation));
		expect(parseAgentLaunchSelectionPresentation(sent)).toEqual(presentation);
		expect(
			parseAgentLaunchSelectionPresentation({
				...sent,
				nextTurn: { ...sent.nextTurn, appliesMidTurn: false },
			}),
		).toBeUndefined();
		expect(
			parseAgentLaunchSelectionPresentation({
				...sent,
				nextTurn: { ...sent.nextTurn, state: "next_step" },
			}),
		).toBeUndefined();
	});

	it("sends what waits for the next turn and why a restart waits for the turn", () => {
		const launch = launchView();
		const settings = agentRuntimeSettingActions({
			provider: "codex",
			launch,
			models: codexModelCatalog,
			observedModel: null,
			busy: false,
			turnRunning: true,
			takesTurnSettings: true,
		});
		const presentation = agentLaunchSelectionPresentation({
			launch,
			settings,
			observedModel: null,
			catalog: { offered: true, status: "idle" },
			nextTurn: { modelWaiting: true, effortWaiting: false, state: "this_turn" },
		});
		expect(presentation).toMatchObject({
			nextTurn: { modelWaiting: true, effortWaiting: false, state: "this_turn" },
			restartsAfterTurn: settings.restartsAfterTurn,
		});
		const sent = JSON.parse(JSON.stringify(presentation));
		expect(parseAgentLaunchSelectionPresentation(sent)).toEqual(presentation);
		expect(
			parseAgentLaunchSelectionPresentation({
				...sent,
				nextTurn: { modelWaiting: "yes", effortWaiting: false, state: "next_turn" },
			}),
		).toBeUndefined();
		expect(
			parseAgentLaunchSelectionPresentation({
				...sent,
				nextTurn: { modelWaiting: true, effortWaiting: false, state: "later" },
			}),
		).toBeUndefined();
		expect(
			parseAgentLaunchSelectionPresentation({ ...sent, restartsAfterTurn: 1 }),
		).toBeUndefined();
		expect(presentationOf(launch)).not.toHaveProperty("nextTurn");
		expect(presentationOf(launch)).not.toHaveProperty("restartsAfterTurn");
	});

	it("sends which model's pick restarts a runtime that takes the others from its next turn, and refuses a malformed mark (#2718)", () => {
		const launch = launchView({ effort: "ultra" });
		const presentation = agentLaunchSelectionPresentation({
			launch,
			settings: agentRuntimeSettingActions({
				provider: "codex",
				launch,
				models: codexModelCatalog,
				observedModel: null,
				busy: false,
				takesTurnSettings: true,
			}),
			observedModel: null,
			catalog: { offered: true, status: "idle" },
			nextTurn: { modelWaiting: false, effortWaiting: false, state: "next_turn" },
		});
		// Luna offers no Ultra: its pick takes the effort back to Auto.
		expect(presentation.modelOptions).toEqual([
			{ value: "gpt-5.6-sol", label: "GPT-5.6 Sol" },
			{ value: "gpt-5.6-luna", label: "GPT-5.6 Luna", restarts: true },
		]);
		const sent = JSON.parse(JSON.stringify(presentation));
		expect(parseAgentLaunchSelectionPresentation(sent)).toEqual(presentation);
		expect(
			parseAgentLaunchSelectionPresentation({
				...sent,
				modelOptions: [{ value: "gpt-5.6-luna", label: "GPT-5.6 Luna", restarts: "yes" }],
			}),
		).toBeUndefined();
		// A runtime that restarts for every pick marks none.
		expect(
			presentationOf(launch).modelOptions.some((option) => "restarts" in option),
		).toBe(false);
	});

	it("says a restart keeps the conversation only where the pane records it, and refuses a malformed flag (#2718)", () => {
		const recorded = presentationOf(launchView({ conversationId: "thread-1" }));
		expect(recorded.keepsConversation).toBe(true);
		const sent = JSON.parse(JSON.stringify(recorded));
		expect(parseAgentLaunchSelectionPresentation(sent)).toEqual(recorded);
		expect(
			parseAgentLaunchSelectionPresentation({ ...sent, keepsConversation: false }),
		).toBeUndefined();
		expect(presentationOf(launchView())).not.toHaveProperty("keepsConversation");
	});

	it("says the owner refuses picks only while it is busy, and refuses a malformed busy state (#2718)", () => {
		const launch = launchView();
		const settings = agentRuntimeSettingActions({
			provider: "codex",
			launch,
			models: codexModelCatalog,
			observedModel: null,
			busy: true,
		});
		const presentation = agentLaunchSelectionPresentation({
			launch,
			settings,
			observedModel: null,
			catalog: { offered: true, status: "idle" },
			busy: true,
		});
		expect(presentation.busy).toBe(true);
		expect(
			parseAgentLaunchSelectionPresentation(JSON.parse(JSON.stringify(presentation))),
		).toEqual(presentation);
		// A window that predates it sends none; a false one is no news either.
		const idle = presentationOf(launchView());
		expect(idle).not.toHaveProperty("busy");
		expect(parseAgentLaunchSelectionPresentation(idle)).toEqual(idle);
		expect(
			parseAgentLaunchSelectionPresentation({ ...idle, busy: false }),
		).toEqual(idle);
		expect(
			parseAgentLaunchSelectionPresentation({ ...presentation, busy: "yes" }),
		).toBeUndefined();
	});

	it("refuses a malformed presentation from another window", () => {
		const presentation = presentationOf(launchView());
		for (const malformed of [
			{ ...presentation, permissionMode: "everything" },
			{ ...presentation, loaded: "yes" },
			{ ...presentation, catalog: { offered: true, status: "busy" } },
			{ ...presentation, modelOptions: [{ value: "", label: "Empty" }] },
			{ ...presentation, effortOptions: [{ value: "high", label: 3 }] },
			{
				...presentation,
				permissionOptions: Array.from({ length: 257 }, (_, index) => ({
					value: `mode-${index}`,
					label: "Mode",
				})),
			},
			{
				...presentation,
				pending: {
					requestId: "request-1",
					selection: { model: null, effort: null, permissionMode: "all" },
				},
			},
			null,
		]) {
			expect(parseAgentLaunchSelectionPresentation(malformed)).toBeUndefined();
		}
	});
});

describe("launch selection commands", () => {
	it("runs each pill command on the same settings handler the pane publishes", async () => {
		const launch = launchView();
		const settings = agentRuntimeSettingActions({
			provider: "codex",
			launch,
			models: codexModelCatalog,
			observedModel: null,
			busy: false,
		});
		const actions = Object.fromEntries(
			Object.keys(settings.actions).map((name) => [
				name,
				vi.fn(async () => ({ outcome: "applied" as const })),
			]),
		) as unknown as typeof settings.actions;
		const run = agentLaunchSelectionCommandRunner(
			{ ...settings, actions },
			launch,
		);
		const commands: AgentLaunchSelectionCommand[] = [
			{ kind: "select", field: "model", value: "gpt-5.6-sol" },
			{ kind: "select", field: "effort", value: null },
			{ kind: "select", field: "permissionMode", value: "default" },
			{ kind: "apply_pending" },
			{ kind: "cancel_pending" },
			{ kind: "load_catalog" },
			{ kind: "check_for_updates" },
			{ kind: "retry_hydration" },
			{ kind: "dismiss_error" },
		];
		for (const command of commands) await run(command);

		expect(actions["settings.model"]).toHaveBeenCalledWith({
			value: "gpt-5.6-sol",
		});
		expect(actions["settings.effort"]).toHaveBeenCalledWith({ value: null });
		expect(actions["settings.permission"]).toHaveBeenCalledWith({
			value: "default",
		});
		expect(actions["settings.applyPending"]).toHaveBeenCalledOnce();
		expect(actions["settings.cancelPending"]).toHaveBeenCalledOnce();
		expect(actions["settings.catalog"]).toHaveBeenCalledOnce();
		// The footer's update check runs where the pane is, not as a pane action.
		expect(checkForAppUpdatesInSettings).toHaveBeenCalledOnce();
		expect(launch.retryHydration).toHaveBeenCalledOnce();
		expect(launch.dismissError).toHaveBeenCalledOnce();
	});

	it("settles with what to say when the owner refused a pick for being busy (#2718)", async () => {
		const launch = launchView({
			pending: {
				requestId: "request-1",
				selection: { model: null, effort: null, permissionMode: "default" },
			},
			applyPendingNow: vi.fn(async () => {}),
			cancelPending: vi.fn(async () => true),
		});
		const busy = agentLaunchSelectionCommandRunner(
			agentRuntimeSettingActions({
				provider: "codex",
				launch,
				models: codexModelCatalog,
				observedModel: null,
				busy: true,
			}),
			launch,
		);
		const refusal = {
			detail: t("agents.runtime.busyRefusedDetail"),
			message: t("agents.runtime.busyRefused"),
		};
		for (const command of [
			{ kind: "select", field: "model", value: "gpt-5.6-sol" },
			{ kind: "select", field: "effort", value: null },
		] satisfies AgentLaunchSelectionCommand[]) {
			expect(await busy(command)).toEqual(refusal);
		}
		// A permission mode never waits (#3902): its refusal says to pick again.
		const permissions = t("agents.runtime.permissionsBusyRefused");
		expect(
			await busy({ kind: "select", field: "permissionMode", value: "default" }),
		).toEqual({ detail: permissions, message: permissions });
		expect(launch.switchSelection).not.toHaveBeenCalled();
		// The pending change is what it waits for: applying or cancelling it
		// is never held (#2718).
		expect(await busy({ kind: "apply_pending" })).toBeUndefined();
		expect(await busy({ kind: "cancel_pending" })).toBeUndefined();
		expect(launch.applyPendingNow).toHaveBeenCalledOnce();
		expect(launch.cancelPending).toHaveBeenCalledOnce();

		// A pick the owner ran says nothing here, even one the switch refused:
		// the switch says so through the launch selection itself.
		const refusedSwitch = launchView({
			switchSelection: vi.fn(async () => ({
				outcome: "refused" as const,
				error: {
					code: "agent_runtime_source_active",
					message: "The session is still working.",
					retryable: true,
				},
			})),
		});
		const idle = agentLaunchSelectionCommandRunner(
			agentRuntimeSettingActions({
				provider: "codex",
				launch: refusedSwitch,
				models: codexModelCatalog,
				observedModel: null,
				busy: false,
			}),
			refusedSwitch,
		);
		expect(
			await idle({ kind: "select", field: "model", value: "gpt-5.6-sol" }),
		).toBeUndefined();
		expect(refusedSwitch.switchSelection).toHaveBeenCalledOnce();
	});

	it("accepts only well-formed commands from another window", () => {
		expect(
			parseAgentLaunchSelectionCommand({
				kind: "select",
				field: "effort",
				value: "max",
				extra: true,
			}),
		).toEqual({ kind: "select", field: "effort", value: "max" });
		expect(parseAgentLaunchSelectionCommand({ kind: "apply_pending" })).toEqual(
			{ kind: "apply_pending" },
		);
		for (const malformed of [
			{ kind: "select", field: "provider", value: "codex" },
			{ kind: "select", field: "model", value: 4 },
			{ kind: "select", field: "model" },
			{ kind: "restart" },
			"apply_pending",
		]) {
			expect(parseAgentLaunchSelectionCommand(malformed)).toBeUndefined();
		}
	});
});
