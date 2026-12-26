import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	refreshInstalledProviders: vi.fn(),
	openCommandTerminalPanel: vi.fn(),
	openTerminal: vi.fn(),
	withDesktopDockview: vi.fn(),
}));

vi.mock("@/lib/agents/agentInstalls", () => ({
	refreshInstalledProviders: mocks.refreshInstalledProviders,
}));
vi.mock("@/lib/workspace/dock", () => ({
	withDesktopDockview: mocks.withDesktopDockview,
}));
vi.mock("@/lib/workspace/dock/openCommandTerminal", () => ({
	openCommandTerminalPanel: mocks.openCommandTerminalPanel,
}));
vi.mock("@/lib/workspace/dock/terminalOpen", () => ({
	openTerminal: mocks.openTerminal,
}));

import {
	providerInstallCommand,
	providerInstallExecutionCommand,
} from "@/lib/agents/providerInstallCommand";
import {
	openProviderInstall,
	providerInstallPane,
} from "@/lib/agents/providerInstallPane";
import { t } from "@/lib/i18n";

const api = { id: "dockview" };

beforeEach(() => {
	mocks.refreshInstalledProviders.mockReset().mockResolvedValue(undefined);
	mocks.openCommandTerminalPanel.mockReset();
	mocks.openTerminal.mockReset().mockResolvedValue(undefined);
	mocks.withDesktopDockview
		.mockReset()
		.mockImplementation((_spaceId, action) => action(api));
});

describe("providerInstallPane", () => {
	const entry = {
		provider: "gemini",
		command: "npm install -g @google/gemini-cli",
	} as const;

	it("runs the official installer visibly and closes only after it succeeds", () => {
		expect(providerInstallPane(entry)).toEqual({
			title: t("agents.install.running", { provider: "Gemini CLI" }),
			command: providerInstallExecutionCommand(entry.provider, entry.command),
			closeOnSuccess: true,
			onExit: expect.any(Function),
		});
		expect(mocks.refreshInstalledProviders).not.toHaveBeenCalled();
	});

	it.each([{ exitCode: 0 }, { exitCode: 1, reason: "failed" }])(
		"detects installed CLIs again when the installer ends: %j",
		(receipt) => {
			providerInstallPane(entry).onExit?.(receipt);
			expect(mocks.refreshInstalledProviders).toHaveBeenCalledOnce();
		},
	);
});

describe("openProviderInstall", () => {
	const claude = {
		provider: "claude",
		command: providerInstallCommand("claude", "linux") ?? "",
	} as const;

	it("opens the command pane in the Space for a start on this computer", () => {
		openProviderInstall(claude, "space-1");
		expect(mocks.openCommandTerminalPanel).toHaveBeenCalledWith("space-1", {
			...providerInstallPane(claude),
			onExit: expect.any(Function),
		});
		expect(mocks.openTerminal).not.toHaveBeenCalled();
	});

	it("types the Host's POSIX installer into a terminal on that SSH Host", () => {
		openProviderInstall(claude, "space-1", { id: "host-1", name: "build-box" });
		expect(mocks.withDesktopDockview).toHaveBeenCalledWith(
			"space-1",
			expect.any(Function),
		);
		expect(mocks.openTerminal).toHaveBeenCalledWith(api, {
			kind: "ssh",
			hostId: "host-1",
			hostName: "build-box",
			commandLine: providerInstallExecutionCommand(
				"claude",
				claude.command,
				"linux",
			),
			title: t("agents.install.running", { provider: "Claude Code" }),
		});
		const [, spec] = mocks.openTerminal.mock.calls[0];
		// Downloaded whole before it runs, never piped half-way into a shell.
		expect(spec.commandLine).toMatch(/^sh -c '_dure_script=\$\(curl -fsSL /);
		expect(spec.commandLine).toContain("https://claude.ai/install.sh");
		expect(mocks.openCommandTerminalPanel).not.toHaveBeenCalled();
		expect(mocks.refreshInstalledProviders).not.toHaveBeenCalled();
	});
});
