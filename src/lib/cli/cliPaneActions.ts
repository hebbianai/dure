import { unmountedPaneActionRefusal } from "@/lib/workspace/pane/paneAction";
import { PaneCommandError } from "@/lib/workspace/pane/paneCommandError";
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
/** Well within the 45 s the server waits once a request is claimed. A state is
 * a read, so it doesn't wait long for a slow attach. */
const WAKE_TIMEOUT_MS = { "pane.state": 1_200, "pane.act": 3_000 };
const WAKE_RECHECK_MS = 50;
const REGISTER_TIMEOUT_MS = 1_000;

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

/** Waits for the terminal of a pane whose Space rests or was just `opened`, for
 * as long as an attach usually takes. One that takes longer answers as it then
 * stands. */
async function wakePane(
	paneId: string,
	opened: boolean,
	timeoutMs: number,
	dependencies: CliPaneActionDependencies,
): Promise<void> {
	const { wakePaneSpace } = await import(
		"@/lib/workspace/desktop/wakePaneSpace"
	);
	if (!wakePaneSpace(paneId) && !opened) return;
	for (let waitedMs = 0; waitedMs < timeoutMs; waitedMs += WAKE_RECHECK_MS) {
		const status = paneActionSnapshot(paneId)?.status;
		if (status !== "detached" && status !== "connecting") return;
		await dependencies.delay(WAKE_RECHECK_MS);
	}
}

/** Opens the Space of a pane that no window has mounted, behind what is on
 * screen, and waits for the pane to say what it can do. */
async function mountPane(
	paneId: string,
	dependencies: CliPaneActionDependencies,
): Promise<PaneActionSnapshot | undefined> {
	const [{ resolvePaneById }, { thisWindowShows }] = await Promise.all([
		import("@/lib/workspace/dock"),
		import("@/lib/workspace/window/spaceWindow"),
	]);
	try {
		await resolvePaneById(paneId, thisWindowShows);
	} catch (error) {
		if (error instanceof PaneCommandError) return undefined;
		throw error;
	}
	for (let waitedMs = 0; waitedMs < REGISTER_TIMEOUT_MS; waitedMs += WAKE_RECHECK_MS) {
		const snapshot = paneActionSnapshot(paneId);
		if (snapshot) return snapshot;
		await dependencies.delay(WAKE_RECHECK_MS);
	}
	return paneActionSnapshot(paneId);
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
	// Claimed first: another window may have answered, and this one must not
	// mount a second copy of its Space.
	const opened = !snapshot;
	if (opened) {
		if (!(await dependencies.claim(reqId))) return true;
		try {
			snapshot = await mountPane(paneId, dependencies);
		} catch (error) {
			// It is claimed, so no other window answers it.
			const { error: refusal } = notMountedPayload(paneId, action === "pane.act");
			const message = error instanceof Error ? error.message : String(error);
			await dependencies.complete(
				reqId,
				{ ok: false, error: { ...refusal, code: "pane_open_failed", message } },
				action,
			);
			return true;
		}
	}
	if (!snapshot) {
		await dependencies.complete(
			reqId,
			notMountedPayload(paneId, action === "pane.act"),
			action,
		);
		return true;
	}

	const rests = snapshot.status === "detached";
	if (action === "pane.state") {
		if (!opened && !(await dependencies.claim(reqId))) return true;
		// Whether the terminals of a Space it just opened attach is the deck's call.
		if (rests && !opened) await wakePane(paneId, false, WAKE_TIMEOUT_MS[action], dependencies);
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
	let run = preparePaneAction(paneId, actionId, params.arguments);
	if (!opened && !(await dependencies.claim(reqId))) return true;
	// What the pane offers without its terminal needs no wake.
	if ((rests || opened) && !snapshot.actions.includes(actionId)) {
		await wakePane(paneId, opened, WAKE_TIMEOUT_MS[action], dependencies);
		run = preparePaneAction(paneId, actionId, params.arguments);
	}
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
