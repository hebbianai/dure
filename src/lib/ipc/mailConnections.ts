// Only account labels, project grants and rule summaries cross this boundary. The native
// client picks and reads the setup file and handles the browser callback.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { appServerTarget } from "@/lib/ipc/appServer";
import { asRecord } from "@/lib/payloadGuards";

// Subscribe before the first read so a grant change cannot fall between them.
export function watchMailConnections(refresh: (reason?: "server") => void, { used, remote }: { used?: () => void; remote?: boolean } = {}) {
	let active = true;
	const read = () => { if (active) refresh(); };
	const unlisten = listen("mail-connections-changed", event => {
		if (!active) return;
		if (event?.payload === "usage") used?.();
		else if (event?.payload === "server") {
			if (remote) refresh("server");
		} else refresh();
	});
	void unlisten.then(read, read);
	return () => {
		active = false;
		void unlisten.then(stop => stop(), () => {});
	};
}

export async function mailSupported(): Promise<boolean> {
	try {
		return await invoke<unknown>("mail_supported") === true;
	} catch {
		return false;
	}
}

export interface MailProject {
	readonly remote?: {
		readonly key: string;
		readonly target: ReturnType<typeof appServerTarget>;
		readonly server: string;
		readonly user: string;
		readonly name: string;
		readonly keyChanged?: boolean;
		readonly used?: { readonly agent: string; readonly at: number };
	};
	readonly id: string;
	readonly scopeId: string;
	readonly rootId: string;
	readonly repositoryId: string;
}

interface AppRule {
	readonly id: string;
	readonly project: MailProject;
	readonly tool: string;
}

export interface AppConnection {
	readonly service: "mail" | "issues" | "custom";
	readonly renewalPending: boolean;
	readonly id: string;
	readonly name: string;
	readonly address: string;
	readonly projects: readonly MailProject[];
	readonly rules: readonly AppRule[];
	readonly needsSignIn: boolean;
	readonly temporary: boolean;
	readonly removing: boolean;
	readonly unsaved: boolean;
}

// DNS checks and the pinned connection stay native. Keep the preview in
// sync with parse_custom_address, including URL's IDNA and port handling.
export function parseCustomAppAddress(raw: string) {
	const value = raw.trim();
	const authority = value.slice(8).split(/[/?#]/, 1)[0];
	if (!/^https:\/\//i.test(value) || !authority || authority.includes("@") ||
		value.includes("#") || value.includes("\\") || /\p{Cc}/u.test(value) ||
		new TextEncoder().encode(value).length > 512) return null;
	try {
		const url = new URL(value);
		const host = url.hostname.replace(/\.+$/, "");
		if (url.username || url.password || url.port === "0" || host.length > 253 ||
			/(^|\.)(localhost|internal|local)$/.test(host) || /^[\d.]+$/.test(host) ||
			host.split(".").some(label => !/^[a-z0-9-]{1,63}$/.test(label) || label.startsWith("-") || label.endsWith("-"))) return null;
		url.hostname = host;
		if (url.href.length > 512) return null;
		return { address: url.href, host: url.host };
	} catch {
		return null;
	}
}

export function customConnect(address: string, signInHost?: string) {
	return mailConnections(signInHost ? { command: "custom_connect", address, signInHost } : { command: "custom_connect", address });
}

function invalid(): never {
	throw new TypeError("Invalid mail settings response");
}

export const isAppId = (value: unknown): value is string =>
	typeof value === "string" && /^[a-f0-9]{32}$/.test(value);

export const isAppToolName = (value: unknown): value is string =>
	typeof value === "string" && /^[a-zA-Z0-9_.-]{1,128}$/.test(value);

function readProject(value: unknown): MailProject {
	const { id, scopeId, rootId, repositoryId, remote } = asRecord(value) ?? {};
	if (typeof id !== "string" || !id || typeof scopeId !== "string" || !scopeId ||
		typeof rootId !== "string" || !rootId || typeof repositoryId !== "string" || !repositoryId) invalid();
	if (remote === undefined) return { id, scopeId, rootId, repositoryId };
	const { key, server, user, name, used, target, keyChanged = false } = asRecord(remote) ?? {};
	if (typeof key !== "string" || !/^[a-f0-9]{64}$/.test(key) ||
		typeof server !== "string" || !server || server === "local" || typeof user !== "string" || !user ||
		typeof name !== "string" || !name || typeof keyChanged !== "boolean") invalid();
	const details = { key, server, user, name, keyChanged, target: appServerTarget(target, server) };
	if (details.target.remote.user !== user) invalid();
	if (used == null) return { id, scopeId, rootId, repositoryId, remote: details };
	const { agent, at } = asRecord(used) ?? {};
	if (typeof agent !== "string" || !agent || typeof at !== "number" || !Number.isSafeInteger(at)) invalid();
	return { id, scopeId, rootId, repositoryId, remote: { ...details, used: { agent, at } } };
}

function readRule(value: unknown): AppRule {
	const { id, project, tool } = asRecord(value) ?? {};
	if (!isAppId(id) || !isAppToolName(tool)) invalid();
	return { id, project: readProject(project), tool };
}

function readConnection(value: unknown): AppConnection {
	const { service = "mail", renewalPending = false, id, name, address, projects, serverProjects = [], rules = [], needsSignIn, temporary, removing, unsaved = false } = asRecord(value) ?? {};
	if ((service !== "mail" && service !== "issues" && service !== "custom") || typeof renewalPending !== "boolean" ||
		!isAppId(id) ||
		typeof name !== "string" || !name || typeof address !== "string" || !address ||
		(service === "custom" && parseCustomAppAddress(address)?.address !== address) ||
		!Array.isArray(projects) || !Array.isArray(serverProjects) || !Array.isArray(rules) || (service !== "custom" && rules.length > 0) ||
		typeof needsSignIn !== "boolean" || typeof temporary !== "boolean" || typeof removing !== "boolean" || typeof unsaved !== "boolean") invalid();
	const grants = projects.map(readProject);
	const remote = serverProjects.map(readProject);
	if (grants.some(p => p.remote) || remote.some(p => !p.remote)) invalid();
	const tools = rules.map(readRule);
	if (tools.some(rule => !grants.some(project => projectKey(project) === projectKey(rule.project)))) invalid();
	return { service, renewalPending, id, name, address, projects: [...grants, ...remote], rules: tools, needsSignIn, temporary, removing, unsaved };
}

export type AppAction =
	| { command: "mail_connections"; passive?: true }
	| { command: "issues_connect" }
	| { command: "custom_connect"; address: string; signInHost?: string }
	| { command: "mail_connect"; name: string | null }
	| { command: "mail_reconnect"; id: string; signInHost?: string }
	| { command: "mail_disconnect" | "mail_retry"; id: string }
	| { command: "mail_remove_rule"; id: string; ruleId: string }
	| { command: "mail_project"; id: string; project: MailProject; allow: boolean };

export async function mailConnections(action: AppAction) {
	const { command, ...args } = action;
	let payload: Record<string, unknown> = args;
	if (action.command === "mail_project" && action.project.remote) {
		const { remote, ...project } = action.project;
		payload = { ...args, project, server: remote.key };
	}
	const response = await invoke<unknown>(command, payload);
	if (response === null && (command === "mail_connect" || command === "mail_reconnect" || command === "issues_connect" || command === "custom_connect")) return null;
	const { connections, issuesHost, missingSignIn = false, unconfirmedRevocation = false, confirmSignInHost } = asRecord(response) ?? {};
	if (!Array.isArray(connections) || typeof missingSignIn !== "boolean" || typeof unconfirmedRevocation !== "boolean") invalid();
	if (issuesHost !== undefined && (typeof issuesHost !== "string" || !issuesHost.trim())) invalid();
	if (confirmSignInHost !== undefined && (typeof confirmSignInHost !== "string" || parseCustomAppAddress(`https://${confirmSignInHost}`)?.host !== confirmSignInHost)) invalid();
	const rows = connections.map(readConnection);
	const issues = rows.filter(row => row.service === "issues");
	if (rows.filter(row => row.service === "custom").length > 16) invalid();
	if (issues.length > 1 || (issues.length && !issuesHost)) invalid();
	return { connections: rows, issuesHost, missingSignIn, unconfirmedRevocation, confirmSignInHost };
}

// The IDE project ID and the backend's registered project are different
// namespaces. Only the desktop can match this terminal's project and SSH
// proof to its grants, including expired connections.
export async function terminalApps(agentId: string, profile: string, session: { sessionId: string; workspaceId: string }) {
	const list = await mailConnections({ command: "mail_connections", passive: true });
	const candidates = list?.connections.filter(row => !row.removing && !row.unsaved &&
		row.projects.some(project => Boolean(project.remote) === (profile !== "local")));
	if (!candidates?.length) return [];
	const ids = await invoke<unknown>("mail_agent_connections", { agentId, profile, session });
	if (!Array.isArray(ids) || !ids.every(isAppId)) invalid();
	return candidates.filter(row => ids.includes(row.id));
}

export async function localMailProjects(servers = false) {
	const response = servers ? await invoke<unknown>("mail_projects", { servers }) : await invoke<unknown>("mail_projects");
	const { projects, complete } = asRecord(response) ?? {};
	if (!Array.isArray(projects) || complete !== true) invalid();
	return projects.map(entry => {
		const { project, name } = asRecord(entry) ?? {};
		if (typeof name !== "string") invalid();
		return { project: readProject(project), name };
	}).filter(row => Boolean(row.project.remote) === servers);
}

// A project can be recreated with its old ID. Keep the original grant
// removable without borrowing the new project's name or identity.
const projectKey = ({ id, scopeId, rootId, repositoryId, remote }: MailProject) =>
	JSON.stringify([id, scopeId, rootId, repositoryId, remote?.key]);

export function mailProjectOptions(grants: readonly MailProject[], local: Awaited<ReturnType<typeof localMailProjects>> = [], rules: readonly AppRule[] = []) {
	const names = new Map(local.map(({ project, name }) => [projectKey(project), name]));
	const granted = new Set(grants.map(projectKey));
	const choices = new Map(grants.map(project => [projectKey(project), project]));
	for (const { project } of local) if (!granted.has(projectKey(project))) choices.set(projectKey(project), project);
	const entries = [...choices].map(([key, project]) => ({ key, project, label: names.get(key) || project.remote?.name || project.id }));
	return entries.map(entry => {
		const { key, project, label } = entry;
		const others = entries.filter(other => other.key !== key && other.label === label && other.project.remote?.server === project.remote?.server);
		const fields = ["id", "scopeId", "rootId", "repositoryId"] as const;
		const detail = fields.filter(field => others.some(other => other.project[field] !== project[field]));
		const projectLabel = detail.length ? `${label} (${detail.map(field => project[field]).join(" · ")})` : label;
		return {
			key, project, projectLabel, granted: granted.has(key),
			rules: rules.filter(rule => projectKey(rule.project) === key),
			label: projectLabel,
		};
	});
}

// Never display native diagnostics, which could include sign-in data.
export function mailError(failure: unknown): string {
	switch (failure) {
		case "custom_invalid_address": return "settings.custom.invalid";
		case "custom_no_self_registration": return "settings.custom.registration";
		case "custom_no_tools":
		case "custom_no_read_only_tools": return "settings.custom.noTools";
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
