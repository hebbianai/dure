import type { AgentChatSessionControllerOptions } from "@/lib/agents/chat/agentChatSessionController";
import type { AgentChatSessionSnapshot } from "@/lib/agents/chat/agentChatSessionView";
import { BACKEND_WAIT_MS, backendRequestWait, DureBackendRequestError } from "@/lib/ipc/dureBackend";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { documentVisibility } from "@/lib/team/client/readMarks";

export function agentChatErrorMessage(error: unknown): string {
	return error instanceof Error && error.message
		? error.message
		: String(error);
}

export function shouldReconnectAgentChat(error: unknown): boolean {
	if (!(error instanceof DureBackendRequestError)) return true;
	return (
		error.failure.kind === "transport" ||
		error.failure.kind === "authority_changed" ||
		(error.failure.kind === "operation" &&
			error.failure.disposition !== "terminal")
	);
}

/** Inspect normally proves liveness before each subscription. Keep the delay
 * across attempts until a usable page arrives. Only the pause is bounded:
 * a runtime replacement can outlive the whole backoff ladder. */
export function createChatReconnect(
	{ setTimer, clearTimer, backend }: AgentChatSessionControllerOptions,
	connect: () => void,
	update: (patch: Partial<AgentChatSessionSnapshot>) => void,
) {
	const after = setTimer ?? ((run, ms) => globalThis.setTimeout(run, ms));
	const clear = clearTimer ?? ((timer) => globalThis.clearTimeout(timer));
	let attempts = 0;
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
		reset() {
			cancel();
			answered();
			attempts = 0;
		},
		async silent() {
			if (!backend || !documentVisibility.visible()) return false;
			return (await backend.status(backend.profile)).says === "unreachable";
		},
		failed(error: unknown, route?: DureBackendRouteAuthorityV1, silent = false) {
			const wait = error instanceof DureBackendRequestError ? backendRequestWait(error.code, silent) : undefined;
			if (wait === "waiting" && busy !== undefined) return wait;
			if (busy !== undefined) clear(busy);
			busy = wait === "waiting" ? after(() => update({ backendWait: "busy" }), BACKEND_WAIT_MS) : undefined;
			const server = route?.target.source === "ssh" ? route.target.remote.host : backend?.profile;
			update({ backendWait: wait, backendServer: server === LOCAL_BACKEND_PROFILE ? undefined : server });
			return wait;
		},
		schedule() {
			if (retry !== undefined || stopSeeing) return;
			const delay = 250 * 2 ** Math.min(attempts++, 4);
			retry = after(() => {
				retry = undefined;
				if (documentVisibility.visible()) return connect();
				stopSeeing = documentVisibility.onChange(() => {
					if (documentVisibility.visible()) connect();
				});
			}, delay);
		},
	};
}
