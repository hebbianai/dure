// @vitest-environment jsdom
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AgentCredentialSwitcher } from "@/components/agents/AgentCredentialSwitcher";
import { t } from "@/lib/i18n";
import type { BackgroundWorkList } from "@/lib/ipc/conversations";
import { useStore } from "@/store";
import { agentFixture, managedBindingFixture } from "@/test/agentFixtures";

const mocks = vi.hoisted(() => ({ read: vi.fn() }));
vi.mock("@/lib/ipc/conversations", async (original) => ({
	...(await original<typeof import("@/lib/ipc/conversations")>()),
	readAgentBackgroundWork: (...args: unknown[]) => mocks.read(...args),
}));

const work = { id: "work", name: "Work" };
const home = { id: "home", name: "Home" };

const running: BackgroundWorkList = {
	items: [
		{ id: "b1", kind: "shell", label: "Watch CI", startedUnixMs: 1 },
		{ id: "b2", kind: "shell", label: "", startedUnixMs: 1 },
	],
	counts: { subagents: 0, workflows: 0, shells: 5, monitors: 0 },
	truncated: true,
};

function menu(pending = true, open = true) {
	render(
		<AgentCredentialSwitcher
			agentId="agent-1"
			provider="codex"
			accounts={[home, work]}
			currentAccount={home}
			followsGlobal={false}
			accountBusy={false}
			disabled={false}
			disabledTitle="Pane account"
			pending={
				pending ? { requestId: "switch-1", targetCredentialId: work.id } : undefined
			}
			onSwitch={vi.fn()}
			onApplyNow={vi.fn()}
			onCancel={vi.fn()}
			open={open}
			onOpenChange={vi.fn()}
		/>,
	);
}

const switchNow = () =>
	screen.getByText(t("agents.account.interruptAndSwitchNow")).closest('[role="menuitem"]');

beforeEach(() => {
	useStore.setState({
		agents: [agentFixture({ runtimeBinding: managedBindingFixture() })],
		sessionAgentRuntimeState: {
			"session-1": { lifecycle: "running", activity: "waiting" },
		} as unknown as ReturnType<typeof useStore.getState>["sessionAgentRuntimeState"],
	});
});
afterEach(() => {
	cleanup();
	mocks.read.mockReset();
});

describe("SwitchNowStops (#2961)", () => {
	it("names the background work that switching now stops, and counts the rest", async () => {
		mocks.read.mockResolvedValue(running);
		menu();
		await screen.findByText(t("agents.account.switchNowStops"));
		expect(switchNow()?.textContent).toBe(
			[
				t("agents.account.interruptAndSwitchNow"),
				t("agents.account.switchNowStops"),
				"Watch CI",
				// One the provider gave no name is named by its kind.
				t("agents.backgroundWork.kind.shell"),
				t("agents.backgroundWork.more", { n: 3 }),
			].join(""),
		);
		expect(mocks.read).toHaveBeenCalledWith("workspace-1", "session-1");
	});

	it("adds nothing when no background work runs, or it can't be read", async () => {
		mocks.read.mockRejectedValue(new Error("unavailable"));
		menu();
		await waitFor(() => expect(mocks.read).toHaveBeenCalled());
		expect(switchNow()?.textContent).toBe(
			t("agents.account.interruptAndSwitchNow"),
		);
	});

	it.each([
		["no switch waits", false, true],
		["the menu is closed", true, false],
	])("reads nothing while %s", (_label, pending, open) => {
		menu(pending, open);
		expect(mocks.read).not.toHaveBeenCalled();
	});
});
