import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({ refreshInstalledProviders: vi.fn() }));

vi.mock("@/lib/agents/agentInstalls", () => ({
	refreshInstalledProviders: mocks.refreshInstalledProviders,
}));

import { providerInstallExecutionCommand } from "@/lib/agents/providerInstallCommand";
import { providerInstallPane } from "@/lib/agents/providerInstallPane";
import { t } from "@/lib/i18n";

beforeEach(() => {
	mocks.refreshInstalledProviders.mockReset().mockResolvedValue(undefined);
});

describe("providerInstallPane", () => {
	const entry = {
		provider: "gemini",
		command: "npm install -g @google/gemini-cli",
	} as const;

	it("runs the official installer visibly and closes only after it succeeds", () => {
		expect(providerInstallPane(entry)).toEqual({
			title: `Gemini CLI ${t("common.install")}`,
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
