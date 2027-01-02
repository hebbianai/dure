// An owner-side shortcut from Work to a private channel this app created.
// It grants nothing. The device's membership log and the host's current
// channel membership decide whether there is still a pair.
import { useMemo, useSyncExternalStore } from "react";
import { clientStorage, flushClientStorage } from "@/lib/persistence/clientStorage";
import { frontendAppChannel } from "@/lib/platform/appChannel";
import { count, record, text } from "@/lib/team/client/wireReaders";
import type { ConversationId, OrganizationId } from "@/lib/team/teamModel";

interface AgentWorkspace {
	agentId: string;
	/** The name the owner chose to share. */
	agentName: string;
	organization: OrganizationId;
}

/** Reuse the same channel request if setup stops after founding the workspace. */
export interface PendingAgentChannel extends AgentWorkspace {
	clientId: string;
}

export interface AgentChannel extends AgentWorkspace {
	conversation: ConversationId;
	/** The last question answered or dismissed, in channel order. */
	through?: number;
}

const prefix = () => `dure.team.agentChannel.v1:${frontendAppChannel()}:`;
const keyOf = (organization: OrganizationId) => prefix() + organization;
const changed = new EventTarget();
// The host has already created the workspace by the time its id is known.
// Keep a failed first write available to Work in this window after Cancel.
// Only a pending request can live here. It never authorizes an invitation.
const unsaved = new Map<string, string>();

export function subscribeAgentChannels(listener: () => void) {
	const storage = (event: StorageEvent) => {
		if (!event.key || event.key.startsWith(prefix())) listener();
	};
	if (typeof window !== "undefined") window.addEventListener("storage", storage);
	changed.addEventListener("change", listener);
	return () => {
		if (typeof window !== "undefined") window.removeEventListener("storage", storage);
		changed.removeEventListener("change", listener);
	};
}

function read(organization: OrganizationId) {
	try {
		return clientStorage.getItem(keyOf(organization));
	} catch {
		return null;
	}
}

function parse(organization: OrganizationId, raw: string | null): AgentChannel | PendingAgentChannel | undefined {
	if (!raw) return;
	try {
		const row = record(JSON.parse(raw));
		if (!row || row.organization !== organization || !text(row.agentId) || !row.agentId ||
			!text(row.agentName) || !row.agentName.trim() || (row.through !== undefined && !count(row.through))) return;
		const workspace = { organization, agentId: row.agentId, agentName: row.agentName };
		if (row.conversation === undefined && row.through === undefined && text(row.clientId) && row.clientId)
			return { ...workspace, clientId: row.clientId };
		if (!text(row.conversation) || !row.conversation) return;
		return { ...workspace, conversation: row.conversation,
			...(row.through !== undefined ? { through: row.through } : {}) };
	} catch {
		return;
	}
}

export function agentChannel(organization: OrganizationId) {
	const link = parse(organization, read(organization));
	return link && "conversation" in link ? link : undefined;
}

export function useAgentChannelSetup(organization: OrganizationId) {
	const raw = useSyncExternalStore(subscribeAgentChannels, () => read(organization) ?? unsaved.get(keyOf(organization)) ?? null);
	return useMemo(() => parse(organization, raw), [organization, raw]);
}

export async function rememberAgentChannel(channel: AgentChannel | PendingAgentChannel): Promise<boolean> {
	const key = keyOf(channel.organization);
	const value = JSON.stringify(channel);
	let saved = false;
	try {
		clientStorage.setItem(key, value);
		await flushClientStorage(key);
		saved = read(channel.organization) === value;
	} catch {
		// The caller shows the storage failure and offers Retry.
	}
	if (saved) unsaved.delete(key);
	else if ("clientId" in channel) unsaved.set(key, value);
	if (saved || "clientId" in channel) changed.dispatchEvent(new Event("change"));
	return saved;
}

export function forgetAgentChannel(organization: OrganizationId) {
	unsaved.delete(keyOf(organization));
	clientStorage.removeItem(keyOf(organization));
	changed.dispatchEvent(new Event("change"));
}
