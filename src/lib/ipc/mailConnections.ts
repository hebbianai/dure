// Only account labels and project grants cross this boundary. The native
// client picks and reads the setup file and handles the browser callback.
import { invoke } from "@tauri-apps/api/core";
import { createDureBackendRequester, resolveSelectedDureBackendRouteAuthority } from "@/lib/ipc/dureBackend";
import { readDureProjects } from "@/lib/ipc/dureProjects";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { asRecord } from "@/lib/payloadGuards";
import { isDureSlugV1 } from "../../../cli/lib/contracts/protocol-identity.mjs";

export async function mailSupported(): Promise<boolean> {
	try {
		return await invoke<unknown>("mail_supported") === true;
	} catch {
		return false;
	}
}

export interface MailConnection {
	readonly id: string;
	readonly name: string;
	readonly address: string;
	readonly projectIds: readonly string[];
	readonly needsSignIn: boolean;
	readonly temporary: boolean;
	readonly removing: boolean;
}

function invalid(): never {
	throw new Error("mail_response_invalid");
}

function readConnection(value: unknown): MailConnection {
	const { id, name, address, projectIds, needsSignIn, temporary, removing } = asRecord(value) ?? {};
	if (typeof id !== "string" || !/^[a-f0-9]{32}$/.test(id) ||
		typeof name !== "string" || !name || typeof address !== "string" || !address ||
		!Array.isArray(projectIds) || !projectIds.every(isDureSlugV1) ||
		typeof needsSignIn !== "boolean" || typeof temporary !== "boolean" || typeof removing !== "boolean") invalid();
	return { id, name, address, projectIds, needsSignIn, temporary, removing };
}

export type MailAction =
	| { command: "mail_connections" }
	| { command: "mail_connect"; name: string | null }
	| { command: "mail_reconnect" | "mail_disconnect"; id: string }
	| { command: "mail_project"; id: string; projectId: string; allow: boolean };

export async function mailConnections({ command, ...args }: MailAction) {
	const response = await invoke<unknown>(command, args);
	if (response === null && (command === "mail_connect" || command === "mail_reconnect")) return null;
	const connections = asRecord(response)?.connections;
	if (!Array.isArray(connections)) invalid();
	return connections.map(readConnection);
}

// A desktop folder ID need not be the project ID that the agent runs under.
export async function localMailProjects() {
	const profileId = LOCAL_BACKEND_PROFILE;
	const authority = await resolveSelectedDureBackendRouteAuthority(profileId);
	if (authority.target.source !== "local") invalid();
	const request = createDureBackendRequester({
		profileId,
		invalidResponseCode: "mail_response_invalid",
		invalidResponseMessage: "settings.mail.projectsFailed",
		backendChangedCode: "mail_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "mail_request_failed",
		requestFailedMessage: "settings.mail.projectsFailed",
	});
	const { projects, complete } = await readDureProjects(request, authority, invalid);
	const names = new Map<string, string>();
	for (const { id, displayName } of projects) {
		if (!isDureSlugV1(id)) continue;
		const duplicate = projects.some((other) => other.id !== id && other.displayName === displayName);
		names.set(id, duplicate ? `${displayName} (${id})` : displayName || id);
	}
	return { names, complete };
}

// Never display native diagnostics, which could include sign-in data.
export function mailError(failure: unknown): string {
	switch (failure) {
		case "invalid_client": return "settings.mail.invalid";
		case "wrong_account": return "settings.mail.wrong";
		case "duplicate": return "settings.mail.duplicate";
		case "storage": return "settings.mail.storage";
		case "sign_in":
		case "reconnect":
		case "timeout": return "settings.mail.signInFailed";
		default: return "settings.mail.unavailable";
	}
}
