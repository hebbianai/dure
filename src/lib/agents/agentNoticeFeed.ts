// Shows the notices (`dure notify`) that backends admit, in the window that
// shows the app's alerts, and tells each backend what the desktop did with
// each of its notices (#1246 S3 PR 8b). The backend already charged each
// notice to its sender and decided its own phones' part, so neither happens
// here again: the desktop shows it as today's message from an agent, under the
// person's switches and mutes.
//
// This computer's own backend raises its phones' part itself. A server's
// backend has no phones of this person, so this window hands each of its
// notices to this computer's backend as well, under the person's name for the
// server (PR 8c). That backend tells no app of a relayed notice, so none is
// shown or relayed twice.

import { agentManagerBackendProfileId } from "@/lib/agents/agentManagerLinkSync";
import { notifyAgentEvent } from "@/lib/agents/agentAttentionNotifier";
import {
	installBackendProfileFeedWatch,
	type SubscribeBackendFeed,
} from "@/lib/agents/backendProfileFeedWatch";
import { resolveSelectedDureBackendRouteAuthority } from "@/lib/ipc/dureBackend";
import { resolveDureBackendSshHost } from "@/lib/ipc/dureBackendRoute";
import {
	type DureAgentNoticeEventV1,
	type DureAgentNoticeV1,
	subscribeDureAgentNotices,
} from "@/lib/ipc/dureAgentNotices";
import { agentNoticeReceipt, relayAgentNotice } from "@/lib/ipc/notifications";
import { useStore } from "@/store";
import type { Agent } from "@/types";

type StoreState = ReturnType<typeof useStore.getState>;

/** This computer's own backend, whose phones this app's hub serves
 * (`dure_phone_hub::host::LOCAL_PROFILE`). */
const LOCAL_PROFILE = "local";

/** The longest server name the hub takes, in code points
 * (`dure_hub_protocol::notice::check_server_name`). */
const MAX_SERVER_NAME = 64;

/** A key the hub takes for a relayed notice's sender: a push id of at most
 * 64 bytes. */
const PHONE_KEY = /^[A-Za-z0-9._:+-]{1,64}$/;

/** The backend an Agent of this app runs on; this computer's own for one no
 * backend runs. */
function backendProfileOf(agent: Agent): string {
	return agentManagerBackendProfileId(agent) ?? LOCAL_PROFILE;
}

/** The backends whose notices this window shows: this computer's own, and
 * each one an Agent of this app runs on. */
export function noticeProfiles(state: Pick<StoreState, "agents">): Set<string> {
	const profiles = new Set([LOCAL_PROFILE]);
	for (const agent of state.agents) profiles.add(backendProfileOf(agent));
	return profiles;
}

/** The app's agent a notice of the backend `profileId` is from: the one with
 * the backend's agent id, else the one bound to the session the sender's key
 * names. Only that backend's own Agents count, so a server cannot name an
 * agent of another. None for a command, or an agent this app does not list. */
export function noticeSenderAgentId(
	profileId: string,
	notice: DureAgentNoticeV1,
): string | null {
	if (!notice.sender) return null;
	const agents = useStore
		.getState()
		.agents.filter((agent) => backendProfileOf(agent) === profileId);
	const { agentId, key } = notice.sender;
	const byId = agents.find((agent) => agent.id === agentId);
	if (byId) return byId.id;
	// By its session only when exactly one agent has it, as a notice the app
	// admits itself is placed (`presenterAgentIdForSession`).
	const bySession = agents.filter((agent) => agent.sessionId === key);
	return bySession.length === 1 ? bySession[0].id : null;
}

/** The person's name for the server the backend `profileId` runs on: its
 * first line, cut to the length the hub takes. Null for a backend on this
 * computer, or a name with nothing left. */
export async function noticeServerName(
	profileId: string,
	resolveRoute: typeof resolveSelectedDureBackendRouteAuthority = resolveSelectedDureBackendRouteAuthority,
): Promise<string | null> {
	const route = await resolveRoute(profileId);
	if (route.target.source !== "ssh") return null;
	const host = resolveDureBackendSshHost(
		route,
		useStore.getState().sshHosts,
		(code) => {
			throw new Error(code);
		},
	);
	const line = host.name.split(/[\r\n]/, 1)[0].trim();
	const name = Array.from(line).slice(0, MAX_SERVER_NAME).join("").trim();
	return name === "" ? null : name;
}

interface ShowNoticeDependencies {
	notify: typeof notifyAgentEvent;
	answer: typeof agentNoticeReceipt;
	relay: typeof relayAgentNotice;
	serverName: (profileId: string) => Promise<string | null>;
}

const defaultDependencies: ShowNoticeDependencies = {
	notify: notifyAgentEvent,
	answer: agentNoticeReceipt,
	relay: relayAgentNotice,
	serverName: (profileId) => noticeServerName(profileId),
};

/** Hands a server's notice to this computer's backend for its phones. One
 * that cannot be handed over is left: the desktop showed it, and its sender
 * was answered. */
async function relayToPhones(
	profileId: string,
	notice: DureAgentNoticeV1,
	dependencies: ShowNoticeDependencies,
): Promise<void> {
	try {
		const server = await dependencies.serverName(profileId);
		if (server === null) return;
		const key = notice.sender?.key;
		await dependencies.relay({
			server,
			notice: notice.id,
			text: notice.text,
			...(key !== undefined && PHONE_KEY.test(key) ? { key } : {}),
		});
	} catch (error) {
		// A code at most: the error never holds the text.
		console.warn(
			"[notices] a server's notice did not reach this computer's phones",
			typeof error === "string" ? error : "relay-failed",
		);
	}
}

/** Shows one notice of the backend `profileId`, tells that backend what the
 * desktop did with it under the subscriber its feed named, and hands a
 * server's notice to this computer's phones. */
export async function showBackendNotice(
	profileId: string,
	notice: DureAgentNoticeV1,
	dependencies: ShowNoticeDependencies = defaultDependencies,
): Promise<void> {
	const relayed =
		profileId === LOCAL_PROFILE
			? Promise.resolve()
			: relayToPhones(profileId, notice, dependencies);
	// The app's `message` policy sends nothing to a phone
	// (`NOTIFICATION_POLICY.message.phone`): a backend raises the phones' part.
	const desktop = await dependencies
		.notify(noticeSenderAgentId(profileId, notice), "message", notice.text, {
			eventId: `notify:${notice.id}`,
		})
		.then((receipt) => receipt.desktop)
		.catch(() => ({ status: "failed" as const, reason: "dispatch-failed" }));
	// An answer that does not arrive leaves the backend's wait to end it.
	await dependencies
		.answer(profileId, {
			notice: notice.id,
			subscriber: notice.subscriber,
			status: desktop.status,
			...("reason" in desktop && desktop.reason
				? { reason: desktop.reason }
				: {}),
		})
		.catch(() => {});
	await relayed;
}

/** Follows the notices of this computer's backend and of each backend this
 * app's Agents run on, while this window shows the app's alerts. */
export function installAgentNoticeFeed(
	subscribe: SubscribeBackendFeed<DureAgentNoticeEventV1> = subscribeDureAgentNotices,
	show: (
		profileId: string,
		notice: DureAgentNoticeV1,
	) => Promise<void> = showBackendNotice,
): () => void {
	return installBackendProfileFeedWatch<DureAgentNoticeEventV1>({
		profiles: noticeProfiles,
		subscribe,
		apply: (profileId, event) => {
			if (event.kind === "notice") void show(profileId, event);
		},
		// A notice missed while the feed was closed is not sent again.
		withdraw: () => {},
	});
}
