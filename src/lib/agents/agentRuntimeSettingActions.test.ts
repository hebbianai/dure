import { describe, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import { codexModelCatalog } from "@/test/providerModelCatalogFixtures";
import type { AgentRuntimeLaunchSelectionView } from "./agentRuntimeLaunchSelection";
import { agentRuntimeSettingActions } from "./agentRuntimeSettingActions";

function fixture(busy = false) {
	const launch: AgentRuntimeLaunchSelectionView = {
		ownerKey: "fixture-runtime",
		loaded: true,
		hydrationError: false,
		model: "gpt-5.6-sol",
		effort: "high",
		permissionMode: "default",
		switching: busy,
		error: null,
		switchSelection: vi.fn(async () => ({ outcome: "applied" as const })),
		retryHydration: vi.fn(),
		dismissError: vi.fn(),
	};
	return {
		launch,
		...agentRuntimeSettingActions({
			provider: "codex",
			launch,
			models: codexModelCatalog,
			observedModel: null,
			busy,
		}),
	};
}

describe("shared runtime setting actions", () => {
	it.each([
		{
			action: "settings.model" as const,
			value: "gpt-5.6-luna",
			expected: {
				model: "gpt-5.6-luna",
				effort: null,
				permissionMode: "skip_permissions",
			},
		},
		{
			action: "settings.effort" as const,
			value: "high",
			expected: {
				model: "gpt-5.6-sol",
				effort: "high",
				permissionMode: "skip_permissions",
			},
		},
		{
			action: "settings.permission" as const,
			value: "default",
			expected: {
				model: "gpt-5.6-sol",
				effort: "ultra",
				permissionMode: "default",
			},
		},
	])(
		"derives $action from the authoritative action-time selection",
		async ({ action, value, expected }) => {
			const { launch, actions } = fixture();
			await actions[action]({
				value,
				expectedSourceRevision: 7,
				expectedConversationId: "original",
			});
			const [update, expectation] = vi.mocked(launch.switchSelection).mock
				.calls[0];
			expect(
				update({
					model: "gpt-5.6-sol",
					effort: "ultra",
					permissionMode: "skip_permissions",
				}),
			).toEqual(expected);
			expect(expectation).toEqual({
				expectedSourceRevision: 7,
				expectedConversationId: "original",
			});
		},
	);

	it("exposes the pending value and requires the observed request for apply or cancel", async () => {
		const { launch } = fixture();
		const applyPendingNow = vi.fn(async () => {});
		const cancelPending = vi.fn(async () => true);
		const { actions } = agentRuntimeSettingActions({
			provider: "codex",
			models: codexModelCatalog,
			observedModel: null,
			busy: false,
			launch: {
				...launch,
				applyPendingNow,
				cancelPending,
				pending: {
					requestId: "pending-2",
					selection: {
						model: "gpt-5.6-sol",
						effort: "xhigh",
						permissionMode: "skip_permissions",
					},
				},
			},
		});
		expect(actions["settings.permission"].definition.current).toMatchObject({
			value: "default",
			pendingValue: "skip_permissions",
			pendingRequestId: "pending-2",
		});
		expect(
			await actions["settings.applyPending"]({
				expectedRequestId: "pending-old",
			}),
		).toMatchObject({ outcome: "refused" });
		expect(applyPendingNow).not.toHaveBeenCalled();
		expect(
			await actions["settings.applyPending"]({
				expectedRequestId: "pending-2",
			}),
		).toMatchObject({ outcome: "applied" });
		expect(applyPendingNow).toHaveBeenCalledOnce();
		expect(
			await actions["settings.cancelPending"]({
				expectedRequestId: "pending-2",
			}),
		).toMatchObject({ outcome: "applied" });
		expect(cancelPending).toHaveBeenCalledOnce();
	});

	it("during a turn, takes a named model or effort from the next turn and keeps a restart for after it", async () => {
		const launch = { ...fixture().launch, effort: "ultra" };
		const settings = agentRuntimeSettingActions({
			provider: "codex",
			launch,
			models: codexModelCatalog,
			observedModel: null,
			busy: false,
			turnRunning: true,
			takesTurnSettings: true,
		});
		const restarts = t("agents.runtime.restartsAfterTurn");
		expect(settings.restartsAfterTurn).toBe(restarts);
		// Luna offers no ultra effort, so it would take the effort back to Auto.
		expect(
			settings.modelOptions.map(({ value, unavailableReason }) => [
				value,
				unavailableReason,
			]),
		).toEqual([
			["gpt-5.6-sol", undefined],
			["gpt-5.6-luna", restarts],
		]);
		expect(
			settings.actions["settings.effort"].definition.parameters.value,
		).toMatchObject({ nullable: false });

		expect(
			await settings.actions["settings.effort"]({ value: "low" }),
		).toMatchObject({ outcome: "applied" });
		expect(vi.mocked(launch.switchSelection).mock.calls[0]?.[2]).toEqual({
			inPlace: true,
		});
		for (const [action, value] of [
			["settings.model", null],
			["settings.model", "gpt-5.6-luna"],
			["settings.effort", null],
			["settings.permission", "default"],
		] as const) {
			expect(await settings.actions[action]({ value })).toMatchObject({
				outcome: "refused",
			});
		}
		expect(launch.switchSelection).toHaveBeenCalledOnce();
	});

	it("between turns, marks only a pick of named settings as taken from the next turn", async () => {
		const { launch } = fixture();
		const { actions } = agentRuntimeSettingActions({
			provider: "codex",
			launch,
			models: codexModelCatalog,
			observedModel: null,
			busy: false,
			takesTurnSettings: true,
		});
		await actions["settings.model"]({ value: "gpt-5.6-luna" });
		await actions["settings.model"]({ value: null });
		await actions["settings.permission"]({ value: "skip_permissions" });
		expect(
			vi.mocked(launch.switchSelection).mock.calls.map((call) => call[2]),
		).toEqual([{ inPlace: true }, undefined, { permission: true }]);
	});

	it("treats picks as restarting when another change already waits for the agent's rest (#2718)", async () => {
		const launch = { ...fixture().launch, effort: "ultra", restartWaiting: true as const };
		const betweenTurns = agentRuntimeSettingActions({
			provider: "codex",
			launch,
			models: codexModelCatalog,
			observedModel: null,
			busy: false,
			takesTurnSettings: true,
		});
		expect(
			betweenTurns.modelOptions.some((option) => "restarts" in option),
		).toBe(false);
		// Pick an effort this model supports, which would apply in place
		// without the waiting restart.
		expect(
			await betweenTurns.actions["settings.effort"]({ value: "low" }),
		).toMatchObject({ outcome: "applied" });
		expect(vi.mocked(launch.switchSelection).mock.calls[0]?.[2]).toBeUndefined();

		const duringTurn = agentRuntimeSettingActions({
			provider: "codex",
			launch,
			models: codexModelCatalog,
			observedModel: null,
			busy: false,
			turnRunning: true,
			takesTurnSettings: true,
		});
		expect(
			await duringTurn.actions["settings.effort"]({ value: "low" }),
		).toMatchObject({
			outcome: "refused",
			error: { code: "pane_action_busy" },
		});
	});

	it("between turns, marks a model whose pick restarts a runtime that takes the others from its next turn", () => {
		const launch = { ...fixture().launch, effort: "ultra" };
		const options = (takesTurnSettings: boolean) =>
			agentRuntimeSettingActions({
				provider: "codex",
				launch,
				models: codexModelCatalog,
				observedModel: null,
				busy: false,
				takesTurnSettings,
			}).modelOptions.map((option) => [
				option.value,
				option.unavailableReason,
				"restarts" in option ? option.restarts : undefined,
			]);
		// Luna offers no ultra effort, so its pick takes the effort back to
		// Auto, which restarts the runtime; it stays offered.
		expect(options(true)).toEqual([
			["gpt-5.6-sol", undefined, undefined],
			["gpt-5.6-luna", undefined, true],
		]);
		// Where every pick restarts, no option is marked: the menu says it once.
		expect(options(false)).toEqual([
			["gpt-5.6-sol", undefined, undefined],
			["gpt-5.6-luna", undefined, undefined],
		]);
		// The selected model is no pick, even where its catalog no longer
		// offers the effort it runs at.
		const selected = agentRuntimeSettingActions({
			provider: "codex",
			launch: { ...launch, model: "gpt-5.6-luna" },
			models: codexModelCatalog,
			observedModel: null,
			busy: false,
			takesTurnSettings: true,
		}).modelOptions.find((option) => option.value === "gpt-5.6-luna");
		expect(selected).not.toHaveProperty("restarts");
	});

	it("refuses every pick during a turn of a runtime that takes none in place", async () => {
		const { launch } = fixture();
		const { actions, restartsAfterTurn } = agentRuntimeSettingActions({
			provider: "codex",
			launch,
			models: codexModelCatalog,
			observedModel: null,
			busy: false,
			turnRunning: true,
		});
		expect(restartsAfterTurn).toBeUndefined();
		expect(await actions["settings.effort"]({ value: "low" })).toMatchObject({
			outcome: "refused",
			error: { code: "pane_action_busy" },
		});
		expect(launch.switchSelection).not.toHaveBeenCalled();
	});

	it("refuses unsupported provider choices and busy panes without invoking a switch", async () => {
		const ready = fixture();
		expect(
			await ready.actions["settings.model"]({ value: "invented-model" }),
		).toMatchObject({ outcome: "refused" });
		expect(ready.launch.switchSelection).not.toHaveBeenCalled();
		const busy = fixture(true);
		expect(
			await busy.actions["settings.permission"]({ value: "default" }),
		).toMatchObject({
			outcome: "refused",
			error: { code: "pane_action_busy" },
		});
		expect(busy.launch.switchSelection).not.toHaveBeenCalled();
	});

	it("accepts a typed model ID when allowCustomModel is set and refuses invalid IDs", async () => {
		const { launch } = fixture();
		const { actions } = agentRuntimeSettingActions({
			provider: "grok",
			launch: { ...launch, model: null, effort: null },
			models: [],
			observedModel: null,
			busy: false,
			allowCustomModel: true,
		});
		expect(
			actions["settings.model"].definition.parameters.value,
		).toEqual({
			type: "string",
			required: true,
			nullable: true,
		});
		expect(
			await actions["settings.model"]({ value: "bad model!" }),
		).toMatchObject({
			outcome: "refused",
			error: { code: "pane_action_arguments_invalid" },
		});
		expect(launch.switchSelection).not.toHaveBeenCalled();

		expect(
			await actions["settings.model"]({ value: "grok-4.5" }),
		).toMatchObject({ outcome: "applied" });
		const [update] = vi.mocked(launch.switchSelection).mock.calls[0];
		expect(
			update({ model: null, effort: "high", permissionMode: "default" }),
		).toEqual({ model: "grok-4.5", effort: null, permissionMode: "default" });

		expect(await actions["settings.model"]({ value: null })).toMatchObject({
			outcome: "applied",
		});
		expect(launch.switchSelection).toHaveBeenCalledTimes(2);

		// Still guards a restarting custom model pick during a running turn.
		const duringTurn = agentRuntimeSettingActions({
			provider: "grok",
			launch: { ...launch, model: "grok-3", effort: "high" },
			models: [],
			observedModel: null,
			busy: false,
			turnRunning: true,
			takesTurnSettings: true,
			allowCustomModel: true,
		});
		expect(
			await duringTurn.actions["settings.model"]({ value: "grok-4.5" }),
		).toMatchObject({
			outcome: "refused",
			error: { code: "pane_action_busy" },
		});
		expect(launch.switchSelection).toHaveBeenCalledTimes(2);
	});
});
