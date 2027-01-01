// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AgentRestartItem } from "@/components/agents/AgentRestartItem";
import { useAgentUpdateRun } from "@/components/agents/useAgentUpdate";
import type { AgentUpdateRowState } from "@/lib/agents/agentUpdate";
import { resetAgentUpdateRunForTest } from "@/lib/agents/agentUpdateRun";
import { t } from "@/lib/i18n";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { useStore } from "@/store";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { managedAgentFixture } from "@/test/agentFixtures";

const mocks = vi.hoisted(() => ({ update: vi.fn(), toast: vi.fn() }));
vi.mock("@/lib/agents/agentUpdateBackend", () => ({
	agentUpdateBackend: {
		update: mocks.update,
		host: () => ({ resting: { kind: "ready", scheduled: false } }),
		asks: () => ({}),
		setAsk: () => {},
		restartAnswered: () => {},
		focused: () => new Set(),
		watchHosts: () => () => {},
		tick: () => () => {},
		now: () => 0,
	},
}));
vi.mock("@/lib/toast", async (original) => ({
	...(await original<object>()),
	showToast: mocks.toast,
}));

const agent = managedAgentFixture({ id: "agent-1" });
const Item = ({
	onSelect,
	children,
}: {
	onSelect: () => void;
	children: ReactNode;
}) => (
	<button type="button" onClick={onSelect}>
		{children}
	</button>
);
/** What Update agents lists beside the entry. */
const Listed = () => <output>{useAgentUpdateRun().rows.length}</output>;
const show = () =>
	render(
		<>
			<AgentRestartItem agent={agent} Item={Item} />
			<Listed />
		</>,
	);
const entry = () => screen.queryByRole("button")?.textContent?.trim();

beforeEach(() => {
	useStore.setState({
		agents: [agent],
		projects: [
			{ id: "project-1", name: "repo", path: "/repo", kind: "local" } as never,
		],
		agentActivity: { [agent.id]: "waiting" },
		agentRuntimeLaunchPresentation: {},
	});
	useBackendCompatibilityStore.setState({
		localBackend: {
			kind: "current",
			profileId: "local",
			version: "0.2.150",
		} as never,
	});
});
afterEach(() => {
	cleanup();
	vi.clearAllMocks();
	resetAgentUpdateRunForTest();
	useBackendCompatibilityStore.setState({ localBackend: null });
});

describe("an agent menu's Restart", () => {
	it("offers the run alone while the row has no pane", () => {
		useStore.setState({ agentActivity: { [agent.id]: "working" } });
		show();
		expect(entry()).toBe("이번 턴이 끝나면 다시 시작");
		act(() => useStore.setState({ agentActivity: { [agent.id]: "waiting" } }));
		expect(entry()).toBe("다시 시작");
	});

	it.each(["applying", "unavailable"] as const)("names the restart action for %s without a status warning", (state) => {
		useStore.setState({
			agentRuntimeLaunchPresentation: {
				[agent.id]: {
					ownerKey: agentRuntimePresentationOwnerKey(agent),
					routeAuthority: testDureBackendRouteAuthority("local", "gen-1"),
					selectionRevision: 1,
					launchSelection: { model: null, effort: null, permissionMode: "default" },
					pendingNativeRehost: state === "applying"
						? { state, operationId: "held", startedAtMs: Date.now() - 30_000 }
						: { state },
				},
			},
		});
		show();
		expect(entry()).toBe(state === "applying" ? t("agents.restart.finish") : t("agents.restart.action"));
		expect(screen.queryByRole("alert")).toBeNull();
	});

	it("forgets an operation when it ends and gives the next one its own 30 seconds", () => {
		vi.useFakeTimers();
		try {
			const held = (operationId: string) => ({
				ownerKey: agentRuntimePresentationOwnerKey(agent),
				routeAuthority: testDureBackendRouteAuthority("local", "gen-1"),
				selectionRevision: 1,
				launchSelection: { model: null, effort: null, permissionMode: "default" as const },
				pendingNativeRehost: { state: "applying" as const, operationId },
			});
			const showHeld = (operationId: string) => useStore.setState({
				agentRuntimeLaunchPresentation: { [agent.id]: held(operationId) },
			});
			showHeld("first");
			show();
			expect(entry()).toBeUndefined();
			act(() => { vi.advanceTimersByTime(29_999); });
			expect(entry()).toBeUndefined();
			act(() => { vi.advanceTimersByTime(1); });
			expect(entry()).toBe(t("agents.restart.finish"));
			act(() => useStore.setState({ agentRuntimeLaunchPresentation: {} }));
			act(() => showHeld("second"));
			expect(entry()).toBeUndefined();
			act(() => { vi.advanceTimersByTime(29_999); });
			expect(entry()).toBeUndefined();
			act(() => { vi.advanceTimersByTime(1); });
			expect(entry()).toBe(t("agents.restart.finish"));
		} finally {
			vi.useRealTimers();
		}
	});

	it("hands the agent to the run, can be taken back while it waits, and isn't listed as an update", async () => {
		const waiting: AgentUpdateRowState = {
			kind: "waiting",
			reason: "agent_working",
			message: "",
		};
		mocks.update.mockResolvedValue(waiting);
		show();
		expect(entry()).toBe(t("agents.restart.action"));
		await act(async () => {
			fireEvent.click(screen.getByRole("button"));
		});
		expect(mocks.update).toHaveBeenCalledExactlyOnceWith(
			expect.objectContaining({ agentId: "agent-1", restart: true }),
		);
		expect(mocks.toast).toHaveBeenCalledExactlyOnceWith(
			t("agents.update.betweenTurns"),
		);
		expect(entry()).toBe(t("agents.restart.cancel"));
		expect(screen.getByRole("status").textContent).toBe("0");

		await act(async () => {
			fireEvent.click(screen.getByRole("button"));
		});
		expect(entry()).toBe(t("agents.restart.action"));
	});

	it("isn't there for an agent that isn't running, or whose backend no restart reaches", () => {
		useStore.setState({ agentActivity: { "agent-1": "exited" } });
		show();
		expect(entry()).toBeUndefined();
		// Parked: its pane offers what runs it again.
		act(() =>
			useStore.setState({
				agentActivity: {},
				agentRuntimeRepair: { "agent-1": {} as never },
			}),
		);
		expect(entry()).toBeUndefined();
		act(() => useStore.setState({ agentRuntimeRepair: {} }));
		expect(entry()).toBe("이번 턴이 끝나면 다시 시작");
		act(() => {
			useBackendCompatibilityStore.setState({ localBackend: null });
		});
		expect(entry()).toBeUndefined();
	});
});
