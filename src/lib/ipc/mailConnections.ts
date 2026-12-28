// Only account labels and project grants cross this boundary. The native
// client picks and reads the setup file and handles the browser callback.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { asRecord } from "@/lib/payloadGuards";

export const onMailConnectionsChanged = (callback: () => void) =>
	listen("mail-connections-changed", () => callback());

export async function mailSupported(): Promise<boolean> {
	try {
		return await invoke<unknown>("mail_supported") === true;
	} catch {
		return false;
	}
}

export interface MailProject {
	readonly id: string;
	readonly scopeId: string;
	readonly rootId: string;
	readonly repositoryId: string;
}

export interface AppConnection {
	readonly service: "mail" | "issues";
	readonly renewalPending: boolean;
	readonly id: string;
	readonly name: string;
	readonly address: string;
	readonly projects: readonly MailProject[];
	readonly needsSignIn: boolean;
	readonly temporary: boolean;
	readonly removing: boolean;
	readonly unsaved: boolean;
}

function invalid(): never {
	throw new TypeError("Invalid mail settings response");
}

function readProject(value: unknown): MailProject {
	const { id, scopeId, rootId, repositoryId } = asRecord(value) ?? {};
	if (typeof id !== "string" || !id || typeof scopeId !== "string" || !scopeId ||
		typeof rootId !== "string" || !rootId || typeof repositoryId !== "string" || !repositoryId) invalid();
	return { id, scopeId, rootId, repositoryId };
}

function readConnection(value: unknown): AppConnection {
	const { service = "mail", renewalPending = false, id, name, address, projects, needsSignIn, temporary, removing, unsaved = false } = asRecord(value) ?? {};
	if ((service !== "mail" && service !== "issues") || typeof renewalPending !== "boolean" ||
		typeof id !== "string" || !/^[a-f0-9]{32}$/.test(id) ||
		typeof name !== "string" || !name || typeof address !== "string" || !address ||
		!Array.isArray(projects) ||
		typeof needsSignIn !== "boolean" || typeof temporary !== "boolean" || typeof removing !== "boolean" || typeof unsaved !== "boolean") invalid();
	return { service, renewalPending, id, name, address, projects: projects.map(readProject), needsSignIn, temporary, removing, unsaved };
}

export type AppAction =
	| { command: "mail_connections" | "issues_connect" }
	| { command: "mail_connect"; name: string | null }
	| { command: "mail_reconnect" | "mail_disconnect" | "mail_retry"; id: string }
	| { command: "mail_project"; id: string; project: MailProject; allow: boolean };

export async function mailConnections({ command, ...args }: AppAction) {
	const response = await invoke<unknown>(command, args);
	if (response === null && (command === "mail_connect" || command === "mail_reconnect" || command === "issues_connect")) return null;
	const { connections, issuesHost, missingSignIn = false } = asRecord(response) ?? {};
	if (!Array.isArray(connections) || typeof missingSignIn !== "boolean") invalid();
	if (issuesHost !== undefined && (typeof issuesHost !== "string" || !issuesHost.trim())) invalid();
	const rows = connections.map(readConnection);
	const issues = rows.filter(row => row.service === "issues");
	if (issues.length > 1 || (issues.length && !issuesHost)) invalid();
	return { connections: rows, issuesHost, missingSignIn };
}

export async function localMailProjects() {
	const { projects, complete } = asRecord(await invoke<unknown>("mail_projects")) ?? {};
	if (!Array.isArray(projects) || complete !== true) invalid();
	return projects.map(entry => {
		const { project, name } = asRecord(entry) ?? {};
		if (typeof name !== "string") invalid();
		return { project: readProject(project), name };
	});
}

// A project can be recreated with its old ID. Keep the original grant
// removable without borrowing the new project's name or identity.
const projectKey = ({ id, scopeId, rootId, repositoryId }: MailProject) =>
	JSON.stringify([id, scopeId, rootId, repositoryId]);

export function mailProjectOptions(grants: readonly MailProject[], local: Awaited<ReturnType<typeof localMailProjects>> = []) {
	const names = new Map(local.map(({ project, name }) => [projectKey(project), name]));
	const granted = new Set(grants.map(projectKey));
	const choices = new Map(grants.map(project => [projectKey(project), project]));
	for (const { project } of local) choices.set(projectKey(project), project);
	const entries = [...choices].map(([key, project]) => ({ key, project, label: names.get(key) || project.id }));
	return entries.map(entry => {
		const { key, project, label } = entry;
		const others = entries.filter(other => other.key !== key && other.label === label);
		const fields = ["id", "scopeId", "rootId", "repositoryId"] as const;
		const detail = fields.filter(field => others.some(other => other.project[field] !== project[field]));
		return {
			key, project, granted: granted.has(key),
			label: detail.length ? `${label} (${detail.map(field => project[field]).join(" · ")})` : label,
		};
	});
}

// Never display native diagnostics, which could include sign-in data.
export function mailError(failure: unknown): string {
	switch (failure) {
		case "invalid_client": return "settings.mail.invalid";
		case "wrong_account": return "settings.mail.wrong";
		case "duplicate": return "settings.apps.duplicate";
		case "storage": return "settings.mail.storage";
		case "sign_in":
		case "reconnect":
		case "timeout": return "settings.mail.signInFailed";
		default: return "settings.apps.unavailable";
	}
}
