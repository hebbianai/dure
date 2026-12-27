import { qaLog } from "@/lib/qa/qaLog";

/** Desktop-switch reconnect probe: opens 9 standalone Hmux terminals on Space A
 * and 2 on Space B, roundtrips between them, and logs warm/cold paint and
 * remount timings to qa.log. Triggered by `echo deskswitch > qa.autorun`. */
export async function runDeskSwitchProbe(): Promise<void> {
	const sleep = (ms: number) =>
		new Promise((resolve) => setTimeout(resolve, ms));
	try {
		const [{ useStore }, { openTerminalPanel }, perf, reportModule] =
			await Promise.all([
				import("@/store"),
				import("@/lib/workspace/dock/terminalOpen"),
				import("@/lib/workspace/performance/workspacePerformance"),
				import("@/lib/workspace/performance/workspacePerformanceReport"),
			]);
		const state = () => useStore.getState();
		const originalWarn = console.warn.bind(console);
		console.warn = (...args: unknown[]) => {
			const text = args.map(String).join(" ");
			if (text.includes("hmux")) qaLog("deskswitch-warn", text);
			originalWarn(...args);
		};
		await sleep(4000);
		const a = state().activeSpaceId;
		if (!a) throw new Error("no active desktop");
		for (let i = 0; i < 8; i++) {
			void openTerminalPanel(a, { kind: "local" });
			await sleep(700);
		}
		await sleep(6000);
		const b = state().addSpace({ activate: true });
		await sleep(2500);
		void openTerminalPanel(b, { kind: "local" });
		await sleep(700);
		void openTerminalPanel(b, { kind: "local" });
		await sleep(5000);
		for (let i = 0; i < 5; i++) {
			state().setActiveSpace(a, "reveal");
			await sleep(1500);
			state().setActiveSpace(b, "reveal");
			await sleep(1500);
		}
		const snapshot = perf.getWorkspacePerformanceSnapshot();
		const report = reportModule.summarizeWorkspacePerformance(snapshot);
		const bindingRuntimes: Record<string, number> = {};
		for (const layout of Object.values(state().layouts)) {
			for (const panel of Object.values(
				(
					layout as {
						panels?: Record<
							string,
							{ params?: { binding?: { runtime?: string } } }
						>;
					}
				)?.panels ?? {},
			)) {
				const runtime = panel?.params?.binding?.runtime ?? "none";
				bindingRuntimes[runtime] = (bindingRuntimes[runtime] ?? 0) + 1;
			}
		}
		qaLog("deskswitch", {
			bindingRuntimes,
			totals: snapshot.totals,
			switchPaint: report.switchPaint,
			remountCost: report.remountCost,
			remountAttach: report.remountAttach,
			terminalAttach: report.terminalAttach,
			roundtrip: snapshot.transitions.slice(-10).map((transition) => ({
				warm: transition.warm,
				cacheState: transition.cacheState,
				paint: transition.workspacePaintMs,
				term: transition.firstTerminalPaintMs,
			})),
		});
	} catch (error) {
		qaLog("deskswitch", { error: String(error) });
	}
}
