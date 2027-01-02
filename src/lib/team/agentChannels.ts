// An owner-side shortcut from Work to a private channel this app created.
// It grants nothing. The device's membership log and the host's current
// channel membership decide whether there is still a pair.
import { useSyncExternalStore } from "react";
import { clientStorage, flushClientStorage } from "@/lib/persistence/clientStorage";
import { frontendAppChannel } from "@/lib/platform/appChannel";
import { count, record, text } from "@/lib/team/client/wireReaders";
import type { ConversationId, OrganizationId } from "@/lib/team/teamModel";

export interface AgentChannel {
	agentId: string;
	/** The name the owner chose to share. */
	agentName: string;
	organization: OrganizationId;
	conversation: ConversationId;
	/** The last top-level question answered or dismissed, in channel order. */
	through?: number;
}

const prefix = () => `dure.team.agentChannel.v1:${frontendAppChannel()}:`;
const keyOf = (organization: OrganizationId) => prefix() + organization;
const changed = new EventTarget();

function subscribe(listener: () => void) {
	const storage = (event: StorageEvent) => {
		if (!event.key || event.key.startsWith(prefix())) listener();
	};
	window.addEventListener("storage", storage);
	changed.addEventListener("change", listener);
	return () => {
		window.removeEventListener("storage", storage);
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

function parse(organization: OrganizationId, raw: string | null): AgentChannel | undefined {
	if (!raw) return;
	try {
		const row = record(JSON.parse(raw));
		if (!row || row.organization !== organization || !text(row.agentId) || !row.agentId ||
			!text(row.agentName) || !row.agentName.trim() || !text(row.conversation) || !row.conversation ||
			(row.through !== undefined && !count(row.through))) return;
		return { organization, agentId: row.agentId, agentName: row.agentName, conversation: row.conversation,
			...(row.through !== undefined ? { through: row.through } : {}) };
	} catch {
		return;
	}
}

export function agentChannel(organization: OrganizationId) {
	return parse(organization, read(organization));
}

export function useAgentChannel(organization: OrganizationId) {
	return parse(organization, useSyncExternalStore(subscribe, () => read(organization)));
}

export async function rememberAgentChannel(channel: AgentChannel): Promise<boolean> {
	const key = keyOf(channel.organization);
	const value = JSON.stringify(channel);
	try {
		clientStorage.setItem(key, value);
		await flushClientStorage(key);
		if (read(channel.organization) !== value) return false;
		changed.dispatchEvent(new Event("change"));
		return true;
	} catch {
		return false;
	}
}

export function forgetAgentChannel(organization: OrganizationId) {
	clientStorage.removeItem(keyOf(organization));
	changed.dispatchEvent(new Event("change"));
}
