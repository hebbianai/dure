import { describe, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import {
	inspectAgentLaunchSelection,
	resolveAboutLaunchFacts,
	resolveAboutSummary,
	stopAndKeepAgent,
	updateAgentLaunchSelection,
} from "@/lib/work/workSideAbout";
import type { Agent } from "@/types";

const AGENT: Agent = {
	id: "agent-a",
	name: "login-fix",
	provider: "claude",
	projectId: "proj-1",
	sessionId: "sess-a",
	sessionKind: "pty",
	worktreePath: "/repo/.worktrees/login-fix",
	branch: "agent/login-fix",
};

describe("resolveAboutSummary", () => {
	it("prefers the GitHub issue title, falls back to the claim note, and omits when unknown", () => {
		expect(
			resolveAboutSummary({
				claim: {
					repository: "/repo/.git",
					holder: "h1",
					note: "Local note",
					paths: [],
				},
				issue: {
					number: 412,
					title: "Say what went wrong when sign-in fails",
					closed: false,
				},
			}),
		).toBe("Say what went wrong when sign-in fails");

		expect(
			resolveAboutSummary({
				claim: {
					repository: "/repo/.git",
					holder: "h1",
					note: "Local note",
					paths: [],
				},
				issue: null,
			}),
		).toBe("Local note");

		expect(resolveAboutSummary({})).toBeUndefined();
	});
});

describe("resolveAboutLaunchFacts", () => {
	it("returns editable Model and Effort pickers from backend selection and catalog without a pane", () => {
		const facts = resolveAboutLaunchFacts({
			provider: "claude",
			selection: { model: "claude-opus-4-6", effort: "high" },
			catalog: {
				models: [
					{
						value: "claude-opus-4-6",
						displayName: "Opus 4.6",
						supportsEffort: true,
						supportedEffortLevels: ["low", "medium", "high"],
					},
					{
						value: "claude-sonnet-4-6",
						displayName: "Sonnet 4.6",
						supportsEffort: true,
						supportedEffortLevels: ["low", "medium", "high"],
					},
				],
			},
			editable: true,
		});
		expect(facts.model).toMatchObject({
			display: "Opus 4.6",
			editable: true,
			checkedValue: "claude-opus-4-6",
		});
		expect(facts.model?.options.map((option) => option.label)).toEqual([
			t("agents.quickDispatch.autoModel"),
			"Opus 4.6",
			"Sonnet 4.6",
		]);
		expect(facts.effort).toMatchObject({
			display: "High",
			editable: true,
			checkedValue: "high",
		});
	});

	it("renders read-only plain text when not backend-editable and omits unknown facts", () => {
		const facts = resolveAboutLaunchFacts({
			provider: "claude",
			selection: { model: "claude-opus-4-6", effort: "high" },
			editable: false,
		});
		expect(facts.model).toMatchObject({
			display: "Opus 4.6",
			editable: false,
		});
		expect(facts.effort).toMatchObject({
			display: "High",
			editable: false,
		});

		expect(
			resolveAboutLaunchFacts({ provider: "claude", editable: false }),
		).toEqual({});
	});
});

describe("inspectAgentLaunchSelection & updateAgentLaunchSelection", () => {
	it("reads committed launchSelection from a stable or closed backend runtime", async () => {
		const inspect = vi
			.fn()
			.mockResolvedValueOnce({
				state: "stable",
				launchSelection: {
					model: "claude-opus-4-6",
					effort: "high",
					permissionMode: "default",
				},
			})
			.mockResolvedValueOnce({
				state: "closed",
				source: {
					selectionRevision: 2,
					interactionProfile: "native_cli",
					launchSelection: {
						model: "claude-sonnet-4-6",
						effort: null,
						permissionMode: "default",
					},
				},
			});
		const createClient = vi.fn().mockReturnValue({ inspect });

		expect(
			await inspectAgentLaunchSelection("agent-a", "local", createClient as never),
		).toEqual({
			model: "claude-opus-4-6",
			effort: "high",
			permissionMode: "default",
		});
		expect(
			await inspectAgentLaunchSelection("agent-a", "local", createClient as never),
		).toEqual({
			model: "claude-sonnet-4-6",
			effort: null,
			permissionMode: "default",
		});
	});

	it("updates model or effort via transitionAgentRuntime without an open pane", async () => {
		const transition = vi.fn().mockResolvedValue(undefined);
		const outcome = await updateAgentLaunchSelection(
			"agent-a",
			"model",
			"claude-sonnet-4-6",
			transition as never,
		);
		expect(outcome).toEqual({});
		expect(transition).toHaveBeenCalledTimes(1);
		const request = transition.mock.calls[0][0];
		expect(request.agentId).toBe("agent-a");
		expect(
			request.targetLaunchSelectionUpdate({
				model: "claude-opus-4-6",
				effort: "high",
				permissionMode: "default",
			}),
		).toEqual({
			model: "claude-sonnet-4-6",
			effort: "high",
			permissionMode: "default",
		});
	});
});

describe("stopAndKeepAgent", () => {
	it("inspects the backend runtime and calls agent_runtime.stop with the exact route authority", async () => {
		const routeAuthority = {
			schemaVersion: 1 as const,
			profileId: "local",
			revision: `sha256:${"a".repeat(64)}`,
			backend: { id: "dure-local", generation: "gen-1" },
			target: { source: "local" as const, hostId: "local" as const },
		};
		const inspect = vi.fn().mockResolvedValue({
			state: "active",
			routeAuthority,
		});
		const stop = vi.fn().mockResolvedValue(undefined);
		const createClient = vi.fn().mockReturnValue({ inspect, stop });

		const result = await stopAndKeepAgent(AGENT, createClient as never);

		expect(result).toEqual({ alreadyStopped: false });
		expect(createClient).toHaveBeenCalledWith({ profileId: "local" });
		expect(inspect).toHaveBeenCalledWith("agent-a");
		expect(stop).toHaveBeenCalledWith("agent-a", routeAuthority);
	});

	it("no-ops when the runtime is already closed", async () => {
		const inspect = vi.fn().mockResolvedValue({ state: "closed" });
		const stop = vi.fn();
		const createClient = vi.fn().mockReturnValue({ inspect, stop });

		const result = await stopAndKeepAgent(AGENT, createClient as never);
		expect(result).toEqual({ alreadyStopped: true });
		expect(stop).not.toHaveBeenCalled();
	});
});
