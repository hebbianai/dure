import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	createHmuxStandaloneTerminalOn: vi.fn(),
	showErrorToast: vi.fn(),
}));

vi.mock("@/lib/workspace/dock/standaloneShellTerminal", () => ({
	createHmuxStandaloneTerminalOn: mocks.createHmuxStandaloneTerminalOn,
}));

vi.mock("@/lib/toast", () => ({
	showErrorToast: mocks.showErrorToast,
}));

import {
	openCommandTerminalOn,
	reportCommandPaneExit,
} from "@/lib/workspace/dock/openCommandTerminal";
import type { DockviewApi } from "dockview-react";

const api = {} as DockviewApi;

beforeEach(() => {
	mocks.createHmuxStandaloneTerminalOn.mockReset().mockResolvedValue({
		sessionId: "term-1",
		workspaceId: "workspace-1",
	});
	mocks.showErrorToast.mockReset();
});

describe("openCommandTerminalOn", () => {
	it("runs the one-shot command as a standalone hmux session", async () => {
		openCommandTerminalOn(api, {
			title: "setup · pnpm install",
			command: "pnpm install",
			cwd: "/repo/.worktrees/agent",
			closeOnSuccess: true,
		});

		expect(mocks.createHmuxStandaloneTerminalOn).toHaveBeenCalledWith(
			api,
			"/repo/.worktrees/agent",
			undefined,
			undefined,
			undefined,
			{
				commandLine: "pnpm install",
				title: "setup · pnpm install",
				closeOnSuccess: true,
			},
		);
		await Promise.resolve();
		expect(mocks.showErrorToast).not.toHaveBeenCalled();
	});

	it("reports a failed command-session create instead of failing silently", async () => {
		mocks.createHmuxStandaloneTerminalOn.mockRejectedValue(
			new Error("hmux unavailable"),
		);

		openCommandTerminalOn(api, { title: "login", command: "codex login" });
		await vi.waitFor(() => expect(mocks.showErrorToast).toHaveBeenCalledOnce());
	});

	it("runs the opener's follow-up once, when its own session exits", async () => {
		const onExit = vi.fn();
		openCommandTerminalOn(api, { title: "install", command: "installer", onExit });
		await vi.waitFor(() =>
			expect(mocks.createHmuxStandaloneTerminalOn).toHaveBeenCalledOnce(),
		);
		await Promise.resolve();

		reportCommandPaneExit("another-session", { exitCode: 0 });
		expect(onExit).not.toHaveBeenCalled();
		reportCommandPaneExit("term-1", { exitCode: 1, reason: "failed" });
		expect(onExit).toHaveBeenCalledExactlyOnceWith({ exitCode: 1, reason: "failed" });
		// A receipt replayed when the pane reattaches finds no follow-up.
		reportCommandPaneExit("term-1", { exitCode: 1, reason: "failed" });
		expect(onExit).toHaveBeenCalledOnce();
	});

	it("keeps the follow-up out of the persisted pane parameters", async () => {
		openCommandTerminalOn(api, {
			title: "install",
			command: "installer",
			closeOnSuccess: true,
			onExit: vi.fn(),
		});
		expect(mocks.createHmuxStandaloneTerminalOn.mock.calls[0]?.[5]).toEqual({
			commandLine: "installer",
			title: "install",
			closeOnSuccess: true,
		});
	});
});
