// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import { t } from "@/lib/i18n";
import { sendNativeAgentPrompt } from "@/lib/ipc/dureAgentNativeInput";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import { useStore } from "@/store";
import { managedAgentFixture, managedBindingFixture, stopFenceFixture } from "@/test/agentFixtures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { watchToldNotices } from "@/lib/work/scheduleNotice";
import { WorkScheduleNotice } from "./WorkScheduleNotice";

vi.mock("@/lib/ipc/dureAgentNativeInput", () => ({ sendNativeAgentPrompt: vi.fn() }));

afterEach(() => {
	cleanup();
	useStore.setState({ agents: [], sessionScheduleNotices: {}, sessionAgentRuntimeState: {} });
	vi.resetAllMocks();
});

function moved(id: string, missed: { turn?: true; handover?: true } = {}) {
	const agent = managedAgentFixture({ id, runtimeBinding: managedBindingFixture({ stopFence: stopFenceFixture() }) });
	useStore.setState({ sessionScheduleNotices: {
		[agent.sessionId]: { local: {
			ownerKey: agentRuntimePresentationOwnerKey(agent),
			routeAuthority: testDureBackendRouteAuthority("backend", "generation"),
			selectionRevision: 4,
			state: "failed", revision: 2, ...missed,
		} },
	} });
	return agent;
}

it("keeps a refusal inline, sends once per click and clears both views on acceptance", async () => {
	const agent = moved("retry");
	const send = vi.mocked(sendNativeAgentPrompt);
	send.mockRejectedValueOnce({ code: "hmux_agent_prompt_refused" })
		.mockResolvedValueOnce({ terminalEpoch: "terminal-epoch-1", recordId: "4" });
	render(<><WorkScheduleNotice agent={agent} name="Deployer" /><WorkScheduleNotice agent={agent} name="Deployer" /></>);
	const button = screen.getAllByRole("button", { name: t("work.scheduleNotice.retry") })[0];
	expect(send).not.toHaveBeenCalled();
	fireEvent.click(button);
	expect(button.hasAttribute("disabled")).toBe(true);
	expect((await screen.findByRole("alert")).textContent).toBe(t("agents.nativeChat.error.refused"));
	fireEvent.click(button);
	await waitFor(() => expect(screen.queryAllByRole("status")).toHaveLength(0));
	expect(send).toHaveBeenCalledTimes(2);
});

it("says that the word to go on was missed only until the agent has worked (#4621)", () => {
	const agent = moved("untold", { turn: true });
	render(<WorkScheduleNotice agent={agent} name="Deployer" />);
	const now = (changed: Partial<HmuxAgentRuntimeState>) => act(() => useStore.setState({ sessionAgentRuntimeState: { [agent.sessionId]: {
		terminalEpoch: stopFenceFixture().terminalEpoch, revision: "1", observedThroughOutputSeq: "1",
		lifecycle: "running", activity: "waiting", attention: "none", source: "process_lifecycle", ...changed,
	} } }));
	const shown = () => screen.queryByRole("status")?.textContent;
	expect(shown()).toBeUndefined();
	now({});
	expect(shown()).toContain(t("work.turnNotice.failed", { name: "Deployer" }));
	for (const worked of [{ activity: "working" }, { attention: "error" }, { turnCompletedCount: "1" }, { terminalEpoch: "another" }] as const) {
		now(worked);
		expect(shown()).toBeUndefined();
	}
	// An interrupted turn leaves no trace on the Host: it stays told.
	now({});
	expect(shown()).toBeDefined();
	useStore.setState({ agents: [agent] });
	const unwatch = watchToldNotices();
	now({ activity: "working" });
	unwatch();
	now({});
	expect(shown()).toBeUndefined();
});

it("dismisses this move without sending and never offers it on a different session", () => {
	const agent = moved("close");
	const { rerender } = render(<WorkScheduleNotice agent={{ ...agent, sessionId: "later" }} name="A" />);
	expect(screen.queryByRole("status")).toBeNull();
	rerender(<WorkScheduleNotice agent={agent} name="A" />);
	fireEvent.click(screen.getByRole("button", { name: t("common.close") }));
	expect(screen.queryByRole("status")).toBeNull();
	expect(sendNativeAgentPrompt).not.toHaveBeenCalled();
});

it("says a move to another provider in one line, until it is closed (#2857)", () => {
	const agent = moved("moved");
	const { [agent.sessionId]: { local } } = useStore.getState().sessionScheduleNotices;
	useStore.setState({ sessionScheduleNotices: { [agent.sessionId]: { local: {
		ownerKey: local.ownerKey, routeAuthority: local.routeAuthority, selectionRevision: 4,
		state: "moved", revision: 0, from: "claude", to: "codex", stoppedBy: "usage_limit", executionProfile: { kind: "provider_default" },
	} } } });
	render(<WorkScheduleNotice agent={agent} name="Deployer" />);
	expect(screen.getByRole("status").textContent).toContain(t("agents.chat.notice.providerMove.limit", { provider: "Codex" }));
	expect(screen.queryByRole("button", { name: t("work.scheduleNotice.retry") })).toBeNull();
	fireEvent.click(screen.getByRole("button", { name: t("common.close") }));
	expect(screen.queryByRole("status")).toBeNull();
});

it("says that an agent on another provider wasn't told what to go on with (#2857)", () => {
	render(<WorkScheduleNotice agent={moved("handover", { handover: true })} name="Deployer" />);
	expect(screen.getByRole("status").textContent).toContain(t("work.scheduleNotice.handoverFailed", { name: "Deployer" }));
	expect(screen.getByRole("button", { name: t("work.scheduleNotice.retry") })).toBeTruthy();
});
