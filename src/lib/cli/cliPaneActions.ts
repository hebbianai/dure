import { unmountedPaneActionRefusal } from "@/lib/workspace/pane/paneAction";
import {
	type PaneActionSnapshot,
	paneActionSnapshot,
	preparePaneAction,
} from "@/lib/workspace/pane/paneActionRegistry";

export interface CliPaneActionRequest {
	reqId: string;
	action: string;
	params: Record<string, unknown>;
}

export interface CliPaneActionDependencies {
	claim(reqId: string): Promise<boolean>;
	complete(
		reqId: string,
		result: Record<string, unknown>,
		action: string,
	): Promise<unknown>;
	/** Only the main window answers for panes no window has mounted, after a
	 * grace period that lets the owning window claim first. */
	isFallbackWindow(): boolean;
	delay(milliseconds: number): Promise<void>;
}

const DETACHED_GRACE_MS = 450;
const NOT_MOUNTED_GRACE_MS = 900;

/** How long this window leaves the request to a window that can say more. Two
 * windows can hold one Space: the pane may be detached here and attached
 * there. `undefined` leaves it to the other windows for good. */
function answerGraceMs(
	snapshot: PaneActionSnapshot | undefined,
	fallbackWindow: boolean,
): number | undefined {
	if (!snapshot) return fallbackWindow ? NOT_MOUNTED_GRACE_MS : undefined;
	return snapshot.status === "detached" ? DETACHED_GRACE_MS : 0;
}

function notMountedPayload(paneId: string, mutation = false) {
	return {
		ok: false,
		error: mutation
			? unmountedPaneActionRefusal(paneId)
			: {
					code: "pane_not_found",
					message: `pane ${paneId} is not mounted in any window`,
					retryable: false,
					nextAction:
						"open the pane in a window, or read its session liveness with `dure spaces show <space-id>`; an Agent pane's ID also selects its Agent for `dure read`, `dure send` and `dure wait`",
				},
	};
}

/** Every window receives the request; the one whose registry holds the pane
 * claims immediately, one that holds it with nothing attached claims later,
 * and the main window claims last only to turn silence into a typed not-found
 * instead of a transport timeout. */
export async function dispatchCliPaneActionRequest(
	request: CliPaneActionRequest,
	dependencies: CliPaneActionDependencies,
): Promise<boolean> {
	const { reqId, action, params } = request;
	if (action !== "pane.state" && action !== "pane.act") return false;
	const paneId = String(params.targetPanelId ?? params.panelId ?? "").trim();
	if (!paneId) {
		if (!(await dependencies.claim(reqId))) return true;
		await dependencies.complete(
			reqId,
			{
				ok: false,
				error: {
					code: "invalid_request",
					message: "targetPanelId is required",
					retryable: false,
				},
			},
			action,
		);
		return true;
	}

	let snapshot: PaneActionSnapshot | undefined;
	// The pane can mount, attach or close during a wait, so read it again after.
	for (let waitedMs = 0; ; ) {
		snapshot = paneActionSnapshot(paneId);
		const graceMs = answerGraceMs(snapshot, dependencies.isFallbackWindow());
		if (graceMs === undefined) return true;
		if (waitedMs >= graceMs) break;
		await dependencies.delay(graceMs - waitedMs);
		waitedMs = graceMs;
	}
	if (!snapshot) {
		if (!(await dependencies.claim(reqId))) return true;
		await dependencies.complete(
			reqId,
			notMountedPayload(paneId, action === "pane.act"),
			action,
		);
		return true;
	}

	if (action === "pane.state") {
		if (!(await dependencies.claim(reqId))) return true;
		const { readCliPaneDiagnostics } = await import("./cliPaneDiagnostics");
		const current = paneActionSnapshot(paneId);
		await dependencies.complete(
			reqId,
			current
				? {
						ok: true,
						pane: { ...current, diagnostics: readCliPaneDiagnostics(paneId) },
					}
				: notMountedPayload(paneId),
			action,
		);
		return true;
	}
	const actionId = String(params.actionId ?? "").trim();
	const run = preparePaneAction(paneId, actionId, params.arguments);
	if (!(await dependencies.claim(reqId))) return true;
	if (!actionId) {
		await dependencies.complete(
			reqId,
			{
				ok: false,
				error: {
					code: "invalid_request",
					message: "actionId is required",
					retryable: false,
					nextAction: snapshot.actions.length
						? `available actions: ${snapshot.actions.join(", ")}`
						: undefined,
				},
			},
			action,
		);
		return true;
	}
	const result = await run();
	const after = paneActionSnapshot(paneId);
	await dependencies.complete(
		reqId,
		result.ok
			? {
					ok: true,
					pane: {
						paneId,
						invoked: actionId,
						...(result.result ? { result: result.result } : {}),
						...(after ? { status: after.status } : {}),
					},
				}
			: { ok: false, error: result.error },
		action,
	);
	return true;
}
