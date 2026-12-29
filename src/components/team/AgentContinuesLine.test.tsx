// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { AgentContinuesLine } from "@/components/team/AgentContinuesLine";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { currentLang, t } from "@/lib/i18n";
import { unbrokenMomentIn } from "@/lib/ui/clockMoment";
import { clockTimeLabel } from "@/lib/ui/clockTime";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";

const settle = vi.hoisted(() => vi.fn((_fault: unknown, _goOn: boolean) => Promise.resolve(true)));
const refresh = vi.hoisted(() => vi.fn());
vi.mock("@/lib/ipc/dureAccountRecovery", async (original) => ({
	...(await original<object>()),
	createAccountRecoveryClient: () => ({ settleFault: settle }),
}));
vi.mock("@/lib/agents/agentRecoveryWaitRuntime", async (original) => ({
	...(await original<object>()),
	refreshAgentRecovery: refresh,
}));

const at = Date.now() + 60_000;
const fault = { agentId: "agent-1", attemptId: "attempt-1", cause: "connection_lost" } as const;
const line = () => document.querySelector("[data-slot=team-agent-now] span")?.textContent;
const goOn = () => screen.getByRole<HTMLButtonElement>("button", { name: t("agents.recovery.goOnNow") });
const leave = () => screen.getByRole<HTMLButtonElement>("button", { name: t("agents.recovery.leaveStopped") });

beforeEach(() => useStore.setState({ agents: [agentFixture({ id: "agent-1" })] }));
afterEach(() => {
	cleanup();
	vi.clearAllMocks();
});

it("says why the answer was cut off and when it goes on", () => {
	const time = t("agents.recovery.goesOnAt", { time: clockTimeLabel(at, currentLang()) });
	const view = render(<AgentContinuesLine atMs={at} fault={fault} />);
	const cause = t("agents.recovery.fault.connectionLost");
	expect(line()).toBe(t("agents.recovery.afterCause", { cause, when: time }));
	// An unknown cause gets no words, and one out of reach no time.
	view.rerender(<AgentContinuesLine atMs={at} fault={{ ...fault, cause: undefined }} />);
	expect(line()).toBe(time);
	view.rerender(<AgentContinuesLine atMs={at} fault={{ ...fault, unreached: true }} />);
	expect(line()).toBe(t("agents.recovery.afterCause", { cause, when: t("agents.recovery.goesOnOnceReached") }));
	// A usage limit's wait has nothing to press here.
	view.rerender(<AgentContinuesLine atMs={at} />);
	expect(line()).toBe(t("agents.row.continuesAt", { time: clockTimeLabel(at, currentLang()) }));
	expect(screen.queryAllByRole("button")).toEqual([]);
});

it("says where the agent goes on when both providers are at their limits", () => {
	const agent = agentFixture({ id: "agent-1", provider: "claude" });
	useAgentAttention.setState({ recoveryResumesOn: { "agent-1": "codex" } });
	render(<AgentContinuesLine atMs={at} agent={agent} />);
	const time = unbrokenMomentIn(currentLang(), at, Date.now());
	expect(line()).toBe(t("agents.chat.recovery.continuesOn", { from: "Claude Code", to: "Codex", time }));
	useAgentAttention.setState({ recoveryResumesOn: {} });
});

it("goes on now, and can still be left stopped while the provider is out of reach", async () => {
	render(<AgentContinuesLine atMs={at} fault={fault} />);
	fireEvent.click(goOn());
	expect(leave().disabled).toBe(true);
	await waitFor(() => expect(refresh).toHaveBeenCalledWith("local"));
	expect(settle).toHaveBeenLastCalledWith(fault, true);
	await waitFor(() => expect(leave().disabled).toBe(false));
	expect(goOn().disabled).toBe(true);
	fireEvent.click(leave());
	await waitFor(() => expect(settle).toHaveBeenLastCalledWith(fault, false));
});

it("says when the choice did not reach the backend, and takes it again", async () => {
	settle.mockRejectedValueOnce(new Error("no answer"));
	render(<AgentContinuesLine atMs={at} fault={fault} />);
	fireEvent.click(leave());
	expect((await screen.findByRole("status")).textContent).toBe("no answer");
	await waitFor(() => expect(leave().disabled).toBe(false));
});
