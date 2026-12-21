// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { ProviderInstallGuidance } from "@/components/agents/ProviderInstallCommandRow";
import { ProviderPreflightError } from "@/lib/agents/providerPreflight";
import { setLang, t } from "@/lib/i18n";

beforeEach(() => setLang("en"));
afterEach(cleanup);

describe("ProviderInstallGuidance", () => {
	it("shows the localized preflight sentence and keeps the native diagnostic beneath it", () => {
		setLang("ko");
		const native =
			"codex was not found; the interactive shell environment did not resolve within 10000 ms";
		const cause = new ProviderPreflightError({
			provider: "codex",
			command: "codex",
			ready: false,
			status: "not_found",
			interactiveEnvironment: "timeout",
			message: native,
			shell: "/bin/zsh",
			cwd: "/repo",
			environmentSource: "login_shell",
			symlinkChain: [],
			executable: false,
			versionTimeoutMs: 10_000,
			recoveryRequiresUserApproval: true,
			suggestedRecovery: [],
		});

		render(<ProviderInstallGuidance failure={{ cause }} />);

		expect(
			screen.getByText(
				t("settings.providers.cli.interactiveEnvironmentTimeout", {
					command: "codex",
				}),
			),
		).toBeTruthy();
		expect(screen.getByText(native)).toBeTruthy();
	});
});
