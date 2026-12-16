import { describe, expect, it } from "vitest";
import { t } from "@/lib/i18n";
import type { ProviderPreflight, ProviderPreflightStatus } from "@/lib/ipc";
import { preflightDisplay } from "@/lib/settings/providerPreflightStatus";

const NATIVE = "kimi was not found in the login or interactive shell PATH";

const make = (
	status: ProviderPreflightStatus,
	fields: Partial<ProviderPreflight> = {},
): ProviderPreflight =>
	({
		provider: "kimi",
		command: "kimi",
		ready: status === "ready",
		status,
		message: NATIVE,
		shell: "/bin/zsh",
		cwd: "/",
		environmentSource: "login_shell",
		symlinkChain: [],
		executable: status === "ready",
		versionTimeoutMs: 10_000,
		recoveryRequiresUserApproval: true,
		suggestedRecovery: [],
		...fields,
	}) as ProviderPreflight;

describe("preflightDisplay", () => {
	it("tells a probe still running apart from one that could not be asked", () => {
		expect(preflightDisplay(undefined)).toEqual({ key: "checking", label: t("common.checking"), tone: "ok" });
		expect(preflightDisplay(null)).toEqual({
			key: "unknown",
			label: t("common.unverified"),
			tone: "warn",
			detail: t("settings.providers.statusCheckFailed"),
		});
	});

	it("calls a ready CLI installed, with no detail beside its path", () => {
		expect(preflightDisplay(make("ready"))).toEqual({ key: "installed", label: t("common.installed"), tone: "ok" });
	});

	// Regression (2026-08-11): an installed claude showed "Not installed" because
	// the login shell's environment timed out. A failed check is not absence.
	it("does not call a CLI missing when the shell environment could not be read", () => {
		expect(preflightDisplay(make("environment_timeout"))).toEqual({
			key: "unknown",
			label: t("common.unverified"),
			tone: "warn",
			detail: t("settings.providers.cli.environmentTimeout", { command: "kimi" }),
			message: NATIVE,
		});
		expect(preflightDisplay(make("environment_failed"))).toEqual({
			key: "unknown",
			label: t("common.unverified"),
			tone: "warn",
			detail: t("settings.providers.cli.environmentFailed", { command: "kimi" }),
			message: NATIVE,
		});
	});

	it("calls a CLI missing only when it was not found on the shell's PATH", () => {
		expect(preflightDisplay(make("not_found"))).toEqual({
			key: "missing",
			label: t("common.notInstalled"),
			tone: "warn",
			detail: t("settings.providers.cli.notFound", { command: "kimi" }),
			message: NATIVE,
		});
		expect(preflightDisplay(make("path_missing"))).toEqual({
			key: "missing",
			label: t("common.notInstalled"),
			tone: "warn",
			detail: t("settings.providers.cli.outsidePath", { command: "kimi" }),
			message: NATIVE,
		});
	});

	// The fix is the link or the permissions, not a reinstall from scratch.
	it("names the path of a CLI that was found but cannot run", () => {
		const link = "/opt/homebrew/bin/kimi";
		expect(preflightDisplay(make("broken_symlink", { commandPath: link }))).toEqual({
			key: "unusable",
			label: t("settings.providers.cli.unusable"),
			tone: "warn",
			detail: t("settings.providers.cli.brokenLink", { path: link }),
			message: NATIVE,
		});
		expect(preflightDisplay(make("not_executable", { commandPath: link }))).toEqual({
			key: "unusable",
			label: t("settings.providers.cli.unusable"),
			tone: "warn",
			detail: t("settings.providers.cli.notExecutable", { path: link }),
			message: NATIVE,
		});
		expect(preflightDisplay(make("not_executable")).detail).toBe(
			t("settings.providers.cli.notExecutable", { path: "kimi" }),
		);
	});

	it("does not call a CLI whose --version failed missing, and says how long it waited", () => {
		expect(preflightDisplay(make("version_timeout"))).toEqual({
			key: "unknown",
			label: t("common.unverified"),
			tone: "warn",
			detail: t("settings.providers.cli.versionTimeout", { command: "kimi", seconds: 10 }),
			message: NATIVE,
		});
		expect(preflightDisplay(make("version_failed"))).toEqual({
			key: "unknown",
			label: t("common.unverified"),
			tone: "warn",
			detail: t("settings.providers.cli.versionFailed", { command: "kimi" }),
			message: NATIVE,
		});
	});

	// A status this build does not know still must not fall to "not installed".
	it("reads a status it does not know as unchecked", () => {
		expect(preflightDisplay(make("future_status" as ProviderPreflightStatus))).toEqual({
			key: "unknown",
			label: t("common.unverified"),
			tone: "warn",
			detail: t("settings.providers.statusCheckFailed"),
			message: NATIVE,
		});
	});

	it("leads with the app's sentence, never the native side's English", () => {
		const statuses: ProviderPreflightStatus[] = [
			"environment_timeout",
			"environment_failed",
			"not_found",
			"path_missing",
			"broken_symlink",
			"not_executable",
			"version_timeout",
			"version_failed",
		];
		for (const status of statuses) {
			const { detail } = preflightDisplay(make(status));
			expect(detail, status).toBeTruthy();
			expect(detail, status).not.toContain(NATIVE);
		}
	});

	// The native words name what a person fixes (a shell's failing line, the
	// CLI's own error); a credential in them never reaches the screen.
	it("keeps the native words beneath, credentials redacted", () => {
		const message =
			"login shell environment exited with exit status: 1: /Users/dure/.zshrc:12: OPENAI_API_KEY=sk-live1234567890 not found";
		expect(preflightDisplay(make("environment_failed", { message })).message).toBe(
			'login shell environment exited with exit status: 1: /Users/dure/.zshrc:12: OPENAI_API_KEY="[redacted]" not found',
		);
		expect(preflightDisplay(make("not_found", { message: "  " }))).not.toHaveProperty("message");
	});
});
