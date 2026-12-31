// Only the signed desktop owns the proposal. Work submits its single-use ID
// and the decision, never a tool, an address or edited arguments.
import { invoke } from "@tauri-apps/api/core";
import { isAppId, isAppToolName, parseCustomAppAddress } from "@/lib/ipc/mailConnections";
import { asRecord } from "@/lib/payloadGuards";
import { disposableListener } from "@/lib/platform/disposableListener";
import { listenWhenReady } from "@/lib/platform/tauriBridge";

const statuses = ["waiting", "sending", "allowed", "denied", "withdrawn", "disconnected", "reconnect", "refused", "changed", "noAccess", "uncertain"] as const;

export type AppWriteChoice = "deny" | "once" | "always";

export interface AppWriteRequest {
	readonly remote?: { readonly profile: string; readonly server: string; readonly agent: string; readonly project: string };
	readonly id: string;
	readonly agentId: string;
	readonly projectId: string;
	readonly sessionId: string;
	readonly workspaceId: string;
	readonly host: string;
	readonly address: string;
	readonly name: string;
	readonly tool: string;
	readonly description: string;
	readonly arguments: string;
	readonly askedMs: number;
	readonly status: typeof statuses[number];
	readonly answeredMs: number | null;
	readonly repeat: boolean;
	readonly destructive: boolean;
	readonly toolChanged: boolean;
	/** Only actions taken under an existing rule carry its ID. */
	readonly ruleId: string | null;
	/** The outcome of Always allow, separate from the service response. */
	readonly saved: boolean | null;
}

function request(value: unknown): AppWriteRequest {
	const {
		id, agentId, projectId, sessionId, workspaceId, host, address, name, tool, description, arguments: args,
		askedMs, answeredMs, repeat, destructive, toolChanged, ruleId, saved, status: state, remote: origin,
	} = asRecord(value) ?? {};
	let remote: AppWriteRequest["remote"];
	if (origin != null) {
		const { profile, server, agent, project } = asRecord(origin) ?? {};
		if (typeof profile !== "string" || !profile || profile === "local" || typeof server !== "string" || !server ||
			typeof agent !== "string" || !agent || typeof project !== "string" || !project || ruleId !== null || saved !== null) {
			throw new TypeError("Invalid server app action");
		}
		remote = { profile, server, agent, project };
	} else if (state === "disconnected") throw new TypeError("Missing app server");
	const status = statuses.find((s) => s === state);
	const target = typeof address === "string" && parseCustomAppAddress(address);
	if (!isAppId(id) ||
		typeof agentId !== "string" || !agentId || typeof projectId !== "string" || !projectId ||
		typeof sessionId !== "string" || !sessionId || typeof workspaceId !== "string" || !workspaceId ||
		!target || target.host !== host || target.address !== address || typeof name !== "string" || !name ||
		!isAppToolName(tool) ||
		typeof description !== "string" || typeof args !== "string" || !args ||
		typeof askedMs !== "number" || !Number.isSafeInteger(askedMs) ||
		(answeredMs !== null && (typeof answeredMs !== "number" || !Number.isSafeInteger(answeredMs))) ||
		typeof repeat !== "boolean" || !status ||
		typeof destructive !== "boolean" || typeof toolChanged !== "boolean" ||
		(ruleId !== null && (!isAppId(ruleId) || status === "waiting")) ||
		(saved !== null && (typeof saved !== "boolean" || ruleId !== null || status === "waiting" || status === "sending")))
		throw new TypeError("Invalid app action");
	return {
		id, agentId, projectId, sessionId, workspaceId, host, address, name, tool, description, arguments: args,
		...(remote && { remote }), askedMs, status, answeredMs, repeat, destructive, toolChanged, ruleId, saved,
	};
}

export function followAppWrites(show: (requests: AppWriteRequest[]) => void) {
	let disposed = false;
	let latest = 0;
	const refresh = async () => {
		if (disposed) return;
		const pass = ++latest;
		try {
			const rows = await invoke<unknown>("app_write_requests");
			if (!disposed && pass === latest) show(Array.isArray(rows) ? rows.map(request) : []);
		} catch {
			// Never present stale approval buttons after a failed read.
			if (!disposed && pass === latest) show([]);
		}
	};
	const stop = disposableListener(
		listenWhenReady("app-write-requests-changed", refresh).then((unlisten) => {
			void refresh();
			return unlisten;
		}),
	);
	return () => {
		disposed = true;
		stop();
	};
}

export async function answerAppWrite(id: string, choice: AppWriteChoice) {
	const reply = await invoke<unknown>("app_write_answer", { id, choice });
	if (typeof reply !== "boolean") throw new TypeError("Invalid app answer");
	return reply;
}
