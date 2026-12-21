/**
 * Dev-only runtime diagnostics. Streams window errors, unhandled rejections
 * and smoke-check results to the vite dev server (`qa.log`) so problems in
 * the real Tauri runtime are visible outside the webview.
 */

import { installQaErrorCapture } from "@/lib/qa/installQaErrorCapture";
import { readQaFlag } from "@/lib/qa/qaFlag";
import { exposeQaHarnessGlobals } from "@/lib/qa/qaHarnessGlobals";
import { qaLog } from "@/lib/qa/qaLog";
import { qaRuntimeErrorLedger } from "@/lib/qa/qaRuntimeErrorLedger";
import { runBootSmokeChecks } from "@/lib/qa/qaSmoke";

export { qaLog } from "@/lib/qa/qaLog";

export function installQa() {
	// DEV always; a production-minified `--mode perf` build also opts in so the
	// frontend perf harness can measure release-representative bundles. A normal
	// production build (MODE="production") tree-shakes this whole module out.
	if (!import.meta.env.DEV && import.meta.env.MODE !== "perf") return;

	installQaErrorCapture(window, console, qaLog, qaRuntimeErrorLedger.record);

	qaLog("boot", {
		tauri: Boolean(
			(window as unknown as Record<string, unknown>).__TAURI_INTERNALS__,
		),
		ua: navigator.userAgent.slice(0, 80),
	});
	void import("@/lib/workspace/performance/workspacePerformance").then(
		({ getWorkspacePerformanceSnapshot }) => {
			const win = window as unknown as {
				__DURE_WORKSPACE_DIAGNOSTICS__?: typeof getWorkspacePerformanceSnapshot;
				__DURE_WORKSPACE_REPORT__?: (
					afterTransitionSequence?: number,
				) => unknown;
			};
			win.__DURE_WORKSPACE_DIAGNOSTICS__ = getWorkspacePerformanceSnapshot;
			void import("@/lib/workspace/performance/workspacePerformanceReport").then(
				({ summarizeWorkspacePerformance }) => {
					win.__DURE_WORKSPACE_REPORT__ = (afterTransitionSequence) =>
						summarizeWorkspacePerformance(getWorkspacePerformanceSnapshot(), {
							afterTransitionSequence,
						});
				},
			);
		},
	);
	void import("@/lib/terminal/qa/terminalStableDiagnostics").then(
		({ terminalStableDiagnosticSnapshot }) => {
			(
				window as unknown as {
					__DURE_TERMINAL_STABILITY__?: typeof terminalStableDiagnosticSnapshot;
				}
			).__DURE_TERMINAL_STABILITY__ = terminalStableDiagnosticSnapshot;
		},
	);
	void import("@/lib/platform/frameSampler").then(({ sampleFrames }) => {
		(
			window as unknown as { __DURE_FRAME_SAMPLE__?: typeof sampleFrames }
		).__DURE_FRAME_SAMPLE__ = sampleFrames;
	});
	void Promise.all([
		import("@/store"),
		import("@/lib/workspace/dock"),
		import("@/lib/workspace/dock/dockRegistry"),
		import("@/lib/files/fileViewerPane"),
		import("@/lib/workspace/dock/standaloneShellTerminal"),
		import("@/lib/workspace/dock/terminalOpen"),
	]).then(
		([
			store,
			dock,
			dockRegistry,
			fileViewerPane,
			standaloneShellTerminal,
			terminalOpen,
		]) => {
			// dock.ts no longer re-exports its former barrel names; recompose the
			// harness namespace from the defining modules so __DURE_DOCK__ keeps the
			// members external QA scripts rely on.
			exposeQaHarnessGlobals(
				window,
				store.useStore,
				{ ...dock, ...dockRegistry, ...fileViewerPane, ...standaloneShellTerminal, ...terminalOpen },
			);
		},
	);

	// Read `/__qa_flag` once and dispatch exact tokens/directives via the
	// unified QA probe registry.
	void (async () => {
		const flag = await readQaFlag();
		if (!flag.raw) return;
		const { dispatchQaFlagProbes } = await import("@/qa/qaProbeRegistry");
		await dispatchQaFlagProbes(flag, qaLog);
	})();

	void runBootSmokeChecks(qaLog);
}
