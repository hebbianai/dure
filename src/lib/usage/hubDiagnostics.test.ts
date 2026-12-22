import { describe, expect, it } from "vitest";
import { t } from "@/lib/i18n";
import {
	type LastHubExit,
	parseHubDiagnosticsReport,
} from "@/lib/ipc/dureHubDiagnostics";
import {
	hubDiagnosticsStateLabel,
	hubExitSummary,
	hubLaunchReasonLabel,
	hubPanicSummaryLine,
} from "./hubDiagnostics";

const baseExit: LastHubExit = {
	processId: 4242,
	generation: "gen-1",
	buildId: "build-1",
	startedAtMs: 1_700_000_000_000,
	lastAliveAtMs: 1_700_003_600_000,
	cause: "shutdown",
	recordedAtMs: 1_700_003_600_000,
	uptimeMs: 3_600_000,
	signal: null,
	error: null,
	lastPanic: null,
};

describe("hubDiagnostics", () => {
	it("parses valid hub diagnostics reports and rejects malformed state", () => {
		expect(
			parseHubDiagnosticsReport({
				state: "running",
				current: {
					processId: 9001,
					generation: "gen-2",
					buildId: "b2",
					startedAtMs: 1000,
					uptimeMs: 5000,
					lastAliveAtMs: 6000,
					launchReason: "restart_unreachable",
					launcherProcessId: 800,
					lastPanic: null,
				},
				lastExit: baseExit,
			}),
		).toMatchObject({
			state: "running",
			current: {
				processId: 9001,
				uptimeMs: 5000,
				launchReason: "restart_unreachable",
			},
			lastExit: {
				processId: 4242,
				cause: "shutdown",
			},
		});

		expect(parseHubDiagnosticsReport({ state: "bogus" })).toBeNull();
		expect(parseHubDiagnosticsReport(null)).toBeNull();
	});

	it("formats localized state, launch reason, and every exit cause", () => {
		expect(hubDiagnosticsStateLabel("running")).toBe(
			t("usage.hubDiagnostics.state.running"),
		);
		expect(hubDiagnosticsStateLabel("running_without_record")).toBe(
			t("usage.hubDiagnostics.state.runningWithoutRecord"),
		);
		expect(hubDiagnosticsStateLabel("not_running")).toBe(
			t("usage.hubDiagnostics.state.notRunning"),
		);

		expect(hubLaunchReasonLabel("first_start")).toBe(
			t("usage.hubDiagnostics.launch.firstStart"),
		);
		expect(hubLaunchReasonLabel("restart_unreachable")).toBe(
			t("usage.hubDiagnostics.launch.restartUnreachable"),
		);
		expect(hubLaunchReasonLabel("replacement")).toBe(
			t("usage.hubDiagnostics.launch.replacement"),
		);
		expect(hubLaunchReasonLabel("activation_recovery")).toBe(
			t("usage.hubDiagnostics.launch.activationRecovery"),
		);
		expect(hubLaunchReasonLabel("unspecified")).toBe(
			t("usage.hubDiagnostics.launch.unspecified"),
		);

		expect(hubExitSummary(baseExit)).toContain("4242");
		expect(
			hubExitSummary({ ...baseExit, cause: "signal", signal: "SIGTERM" }),
		).toContain("SIGTERM");
		expect(
			hubExitSummary({ ...baseExit, cause: "error", error: "address in use" }),
		).toContain("address in use");
		expect(hubExitSummary({ ...baseExit, cause: "panic" })).toContain("4242");
		expect(
			hubExitSummary({ ...baseExit, cause: "unrecorded", recordedAtMs: null }),
		).toContain("4242");
	});

	it("formats panic summary lines only when fixed message or location exists", () => {
		expect(
			hubPanicSummaryLine({
				atMs: 1000,
				message: "invariant failed",
				location: "src/serve.rs:10",
			}),
		).toBe("invariant failed · src/serve.rs:10");
		expect(
			hubPanicSummaryLine({
				atMs: 1000,
				message: null,
				location: "src/serve.rs:10",
			}),
		).toBe("src/serve.rs:10");
		expect(
			hubPanicSummaryLine({ atMs: 1000, message: null, location: null }),
		).toBeNull();
	});
});
