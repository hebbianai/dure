import type { AgentChatSessionSnapshot } from "@/lib/agents/chat/agentChatSessionView";
import { BACKEND_WAIT_MS, backendRequestWait, DureBackendRequestError } from "@/lib/ipc/dureBackend";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import type { WorkspaceStatus } from "@/lib/ipc/backendWorkspace";
import { documentVisibility } from "@/lib/team/client/readMarks";

type TimerHandle = ReturnType<typeof setTimeout> | number;
type Probe = "deferred" | "silent" | "answered";

export interface ChatReconnectOptions {
	backend?: {
		profile: string;
		status(profile: string): Promise<WorkspaceStatus>;
		serverName(route?: DureBackendRouteAuthorityV1): string | undefined;
	};
	setTimer?: (callback: () => void, delayMs: number) => TimerHandle;
	clearTimer?: (timer: TimerHandle) => void;
}

/** Inspect normally proves liveness before each subscription. Keep the delay
 * across attempts until a usable page arrives. Only the pause is bounded:
 * a runtime replacement can outlive the whole backoff ladder. */
export function createChatReconnect(
	{ setTimer, clearTimer, backend }: ChatReconnectOptions,
	connect: () => void,
	update: (patch: Partial<AgentChatSessionSnapshot>) => void,
) {
	const after = setTimer ?? ((run, ms) => globalThis.setTimeout(run, ms));
	const clear = clearTimer ?? ((timer) => globalThis.clearTimeout(timer));
	let attempts = 0;
	let actions = 0;
	let replacing = false;
	const needed = () => actions > 0 || replacing || documentVisibility.visible();
	let retry: ReturnType<typeof after> | undefined;
	let busy: ReturnType<typeof after> | undefined;
	let stopSeeing: (() => void) | undefined;
	const cancel = () => {
		if (retry !== undefined) clear(retry);
		retry = undefined;
		stopSeeing?.();
		stopSeeing = undefined;
	};
	const answered = () => {
		if (busy !== undefined) clear(busy);
		busy = undefined;
		update({ backendWait: undefined, backendServer: undefined });
	};
	return {
		cancel,
		answered,
		// An outside sender can join a pane that is already waiting for visibility.
		retain() {
			actions += 1;
			if (stopSeeing) connect();
			return () => { actions -= 1; };
		},
		replacingRuntime() {
			replacing = true;
			answered();
		},
		reset() {
			replacing = false;
			cancel();
			answered();
			attempts = 0;
		},
		async probe(error: unknown): Promise<Probe | undefined> {
			if (!(error instanceof DureBackendRequestError) || backendRequestWait(error.code) !== "waiting") return;
			if (!backend || !needed()) return "deferred";
			return (await backend.status(backend.profile)).says === "unreachable" ? "silent" : "answered";
		},
		failed(error: unknown, route?: DureBackendRouteAuthorityV1, probe?: Probe) {
			const wait = probe === "silent" ? "unreachable"
				: error instanceof DureBackendRequestError ? backendRequestWait(error.code) : undefined;
			const confirmed = wait === "waiting" && probe !== "deferred";
			if (confirmed && busy !== undefined) return wait;
			if (busy !== undefined) clear(busy);
			busy = confirmed ? after(() => update({ backendWait: "busy" }), BACKEND_WAIT_MS) : undefined;
			update({ backendWait: wait, backendServer: wait ? backend?.serverName(route) : undefined });
			return wait;
		},
		schedule() {
			if (retry !== undefined || stopSeeing) return;
			const delay = 250 * 2 ** Math.min(attempts++, 4);
			retry = after(() => {
				retry = undefined;
				if (needed()) return connect();
				stopSeeing = documentVisibility.onChange(() => {
					if (documentVisibility.visible()) connect();
				});
			}, delay);
		},
	};
}
