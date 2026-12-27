// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { AgentKeepAwakeItem } from "@/components/agents/AgentKeepAwakeItem";
import { t } from "@/lib/i18n";
import { useStore } from "@/store";
import { managedAgentFixture } from "@/test/agentFixtures";

const mocks = vi.hoisted(() => ({ get: vi.fn(), set: vi.fn(), client: vi.fn(), toast: vi.fn() }));
vi.mock("@/lib/ipc/dureAgentKeepAwake", () => ({
	createAgentKeepAwakeClient: (profileId: string) => {
		mocks.client(profileId);
		return { get: mocks.get, set: mocks.set };
	},
}));
vi.mock("@/lib/toast", async (original) => ({ ...(await original<object>()), showErrorToast: mocks.toast }));

const agent = managedAgentFixture({ id: "agent-1" });
const Item = ({ disabled, onSelect, children }: { disabled?: boolean; onSelect: () => void; children: ReactNode }) => (
	<button type="button" disabled={disabled} onClick={onSelect}>
		{children}
	</button>
);
/** The menu as it opens, once its backend answered. */
const open = async () => {
	cleanup();
	await act(async () => {
		render(<AgentKeepAwakeItem agent={agent} Item={Item} />);
	});
};
const entry = () => screen.queryByRole("button")?.textContent?.trim();

beforeEach(() => {
	useStore.setState({
		agents: [agent],
		projects: [{ id: "project-1", name: "repo", path: "/repo", kind: "local" } as never],
	});
	let kept = false;
	mocks.get.mockImplementation(async () => ({ keepAwake: kept, routeAuthority: "read-from" }));
	mocks.set.mockImplementation(async (_agentId: string, keepAwake: boolean) => {
		kept = keepAwake;
	});
});
afterEach(() => {
	cleanup();
	vi.clearAllMocks();
});

it("keeps the agent awake on the backend it runs on, and offers the way back", async () => {
	await open();
	expect(entry()).toBe(t("agents.keepAwake.on"));
	fireEvent.click(screen.getByRole("button"));
	expect(mocks.client).toHaveBeenLastCalledWith("local");
	expect(mocks.set).toHaveBeenLastCalledWith("agent-1", true, "read-from");
	await open();
	expect(entry()).toBe(t("agents.keepAwake.off"));
	fireEvent.click(screen.getByRole("button"));
	expect(mocks.set).toHaveBeenLastCalledWith("agent-1", false, "read-from");
	expect(mocks.toast).not.toHaveBeenCalled();
});

it("can't be chosen before the backend answers, and is gone when it can't say", async () => {
	let refuse!: (error: Error) => void;
	mocks.get.mockReturnValue(new Promise((_, reject) => { refuse = reject; }));
	await open();
	expect((screen.getByRole("button") as HTMLButtonElement).disabled).toBe(true);
	await act(async () => refuse(new Error("missing")));
	expect(entry()).toBeUndefined();
});

it("says so when the choice wasn't saved", async () => {
	mocks.set.mockRejectedValue(new Error("offline"));
	await open();
	await act(async () => {
		fireEvent.click(screen.getByRole("button"));
	});
	expect(mocks.toast).toHaveBeenCalledOnce();
});
