import { describe, expect, it, vi } from "vitest";
import type { AgentLaunchSelectionPresentationV1 } from "@/lib/agents/agentLaunchSelectionSurface";
import { t } from "@/lib/i18n";
import {
	resolveAboutLaunchFacts,
	resolveAboutSummary,
	stopAndKeepAgent,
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

const BASE_PRESENTATION: AgentLaunchSelectionPresentationV1 = {
	loaded: true,
	hydrationError: false,
	model: "claude-opus-4-6",
	effort: "high",
	permissionMode: "default",
	switching: false,
	error: null,
	observedModel: null,
	catalog: { offered: true, status: "idle" },
	modelOptions: [
		{ value: "claude-opus-4-6", label: "Opus 4.6" },
		{ value: "claude-sonnet-4-6", label: "Sonnet 4.6" },
	],
	effortOptions: [
		{ value: "high", label: "High" },
		{ value: "medium", label: "Medium" },
	],
	permissionOptions: [],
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
	it("returns editable Model and Effort pickers when the pane publishes options", () => {
		const facts = resolveAboutLaunchFacts({ presentation: BASE_PRESENTATION });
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

	it("falls back to plain text from stored launch selection when the pane is not open here, and omits unknown facts", () => {
		const facts = resolveAboutLaunchFacts({
			fallbackSelection: { model: "claude-opus-4-6", effort: "high" },
		});
		expect(facts.model).toMatchObject({
			display: "Opus 4.6",
			editable: false,
		});
		expect(facts.effort).toMatchObject({
			display: "High",
			editable: false,
		});

		expect(resolveAboutLaunchFacts({})).toEqual({});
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
