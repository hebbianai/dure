// Shows the notices (`dure notify`) that backends admit, in the window that
// shows the app's alerts, and tells each backend what the desktop did with
// each of its notices (#1246 S3 PR 8b). The backend already charged each
// notice to its sender and decided its own phones' part, so neither happens
// here again: the desktop shows it as today's message from an agent, under the
// person's switches and mutes.
//
// This computer's own backend raises its phones' part itself. The phones
// paired with this computer are not a server's, so this window hands an
// agent's notice from a server to this computer's backend as well, under the
// person's name for the server (PR 8c). That backend tells no app of a relayed
// notice, so none is shown or relayed twice. A phone that is paired with the
// server too, and has the notice from there, is left out (#2247).
//
// An agent's notice is kept as its message in its conversation with the
// person. While a window shows the newest of that conversation, the person
// reads it there, and the desktop is not sent it (#2968).

import { agentManagerBackendProfileId } from "@/lib/agents/agentChangeWatch";
import { notifyAgentEvent } from "@/lib/agents/agentAttentionNotifier";
import { agentNotificationsMuted } from "@/lib/agents/agentNotificationMute";
import {
	type BackendProfileFeed,
	installBackendProfileFeedWatch,
	type SubscribeBackendFeed,
} from "@/lib/agents/backendProfileFeedWatch";
import { agentOnHost } from "@/lib/hub/agentOnHost";
import { currentHubAlertRules } from "@/lib/hub/alertRules";
import { agentSeatKey } from "@/lib/hub/sidebarLayout";
import { resolveSelectedDureBackendRouteAuthority } from "@/lib/ipc/dureBackend";
import { listDureBackendProfilesIfAny } from "@/lib/ipc/dureBackendProfiles";
import { resolveDureBackendSshHost } from "@/lib/ipc/dureBackendRoute";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import {
	type DureAgentNoticeEventV1,
	type DureAgentNoticeV1,
	subscribeDureAgentNotices,
} from "@/lib/ipc/dureAgentNotices";
import {
	type AgentNoticeReceipt,
	agentNoticeAdmit,
	agentNoticeReceipt,
	type RelayedAgentNotice,
	relayAgentNotice,
	shownServerName,
} from "@/lib/ipc/notifications";
import { sameSshAddress } from "@/lib/ssh/sshAddress";
import { notifyPrefs } from "@/lib/settings/notify";
import type { ChatMessagePlace } from "@/lib/team/chatAlerts";
import { followWindowChatViews, windowChatViews } from "@/lib/team/chatViews";
import { useStore } from "@/store";
import type { Agent } from "@/types";

type StoreState = ReturnType<typeof useStore.getState>;

/** A key the hub takes for a relayed notice's sender: a push id of at most
 * 64 bytes. */
const PHONE_KEY = /^[A-Za-z0-9._:+-]{1,64}$/;

/** How often a relay the backend rate-limited is tried in all, and the
 * longest it waits between two tries. The server's one budget lets one
 * through every 20 s, so a burst of a few reaches the phones in about a
 * minute. */
const RELAY_TRIES = 4;
const MAX_RELAY_WAIT_MS = 60_000;

/** The backend an Agent of this app runs on; this computer's own for one no
 * backend runs. */
function backendProfileOf(agent: Agent): string {
	return agentManagerBackendProfileId(agent) ?? LOCAL_BACKEND_PROFILE;
}

/** The backends whose notices this window shows: this computer's own, and
 * each one an Agent of this app runs on. */
export function noticeProfiles(state: Pick<StoreState, "agents">): Set<string> {
	const profiles = new Set([LOCAL_BACKEND_PROFILE]);
	for (const agent of state.agents) profiles.add(backendProfileOf(agent));
	return profiles;
}

/** The profiles that reach the backend `profileId` does: itself and, for a
 * server registered as two Hosts, the other's. By the address each profile
 * dials, never by what a Host's entry says now: an edited Host must not let
 * one server name another's agents. Itself alone while the profiles can't be
 * read. */
export async function profilesOfBackend(
	profileId: string,
	list: typeof listDureBackendProfilesIfAny = listDureBackendProfilesIfAny,
): Promise<ReadonlySet<string>> {
	if (profileId === LOCAL_BACKEND_PROFILE) return new Set([profileId]);
	const profiles = await list().catch(() => []);
	const own = profiles.find(({ id }) => id === profileId)?.target;
	return new Set([
		profileId,
		...profiles
			.filter(
				({ target }) =>
					own?.source === "ssh" &&
					target.source === "ssh" &&
					sameSshAddress(own.remote, target.remote),
			)
			.map(({ id }) => id),
	]);
}

/** The app's agent a notice of the backend that `profileIds` reach is from:
 * the one with the backend's agent id, else the one bound to the session the
 * sender's key names. Only that backend's own Agents count, so a server
 * cannot name an agent of another. None for a command, or an agent this app does not list. */
export function noticeSenderAgentId(
	profileIds: ReadonlySet<string>,
	notice: DureAgentNoticeV1,
): string | null {
	if (!notice.sender) return null;
	const agents = useStore
		.getState()
		.agents.filter((agent) => profileIds.has(backendProfileOf(agent)));
	const { agentId, key } = notice.sender;
	const byId = agents.find((agent) => agent.id === agentId);
	if (byId) return byId.id;
	// By its session only when exactly one agent has it, as a notice the app
	// admits itself is placed (`presenterAgentIdForSession`).
	const bySession = agents.filter((agent) => agent.sessionId === key);
	return bySession.length === 1 ? bySession[0].id : null;
}

/** The person's name for the server the backend `profileId` runs on, as
 * the hub takes it (`hub_shown_server_name`: its first line, without controls
 * or characters nobody sees, cut to 64 code points), so the desktop title and
 * the phone's "via …" read the same. Null for a backend on this computer, or
 * a name with nothing left. */
export async function noticeServerName(
	profileId: string,
	resolveRoute: typeof resolveSelectedDureBackendRouteAuthority = resolveSelectedDureBackendRouteAuthority,
	clean: typeof shownServerName = shownServerName,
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
	return clean(host.name);
}

interface ShowNoticeDependencies {
	admit: typeof agentNoticeAdmit;
	notify: typeof notifyAgentEvent;
	answer: typeof agentNoticeReceipt;
	relay: typeof relayAgentNotice;
	serverName: (profileId: string) => Promise<string | null>;
	profiles: (profileId: string) => Promise<ReadonlySet<string>>;
	wait: (ms: number) => Promise<void>;
	/** Whether the person is looking at the newest message of `place`, and
	 * wants no notification of what they see. */
	inView: (place: ChatMessagePlace) => boolean;
}

const defaultDependencies: ShowNoticeDependencies = {
	admit: agentNoticeAdmit,
	notify: notifyAgentEvent,
	answer: agentNoticeReceipt,
	relay: relayAgentNotice,
	serverName: (profileId) => noticeServerName(profileId),
	profiles: (profileId) => profilesOfBackend(profileId),
	wait: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
	inView: (place) =>
		notifyPrefs().suppressWhenVisible && windowChatViews.shows(place),
};

/** A code at most: an error here never holds the notice's text. */
function warnRelay(error: unknown): void {
	console.warn(
		"[notices] a server's notice did not reach this computer's phones",
		typeof error === "string" ? error : "relay-failed",
	);
}

/** The key the phones list the agent `agentId` of the backend `profileId`
 * by, and the Host it runs on, while a relay of its notice may go: the agent
 * is still on that backend, not muted, and messages from agents are on. Null
 * otherwise. */
function relaySender(
	profileId: string,
	agentId: string | null,
): Pick<RelayedAgentNotice, "key" | "onHost"> | null {
	const { agents, projects } = useStore.getState();
	const agent = agents.find(
		(each) => each.id === agentId && backendProfileOf(each) === profileId,
	);
	const key = agent && agentSeatKey(agent);
	if (
		!agent ||
		!key ||
		!PHONE_KEY.test(key) ||
		agentNotificationsMuted(agent) ||
		!currentHubAlertRules().agentMessages
	)
		return null;
	return { key, onHost: agentOnHost(agent, projects) };
}

/** Hands a server agent's notice to this computer's backend for its phones,
 * under the key the phone lists that agent by, as this app knows it. Only
 * what the phones would take goes, since each relay spends the server's
 * budget and this computer's: not a command's (its push names no server, so
 * it would read as this computer's), not a muted agent's, and none while
 * messages from agents are off. All of that is
 * read again before each try, so a wait never outlives a mute or a removal.
 * One that cannot be handed over is left: the desktop showed it, and its
 * sender was answered. */
async function relayToPhones(
	profileId: string,
	server: string,
	agentId: string | null,
	notice: DureAgentNoticeV1,
	dependencies: ShowNoticeDependencies,
): Promise<void> {
	try {
		for (let tried = 1; ; tried += 1) {
			const sender = relaySender(profileId, agentId);
			if (sender === null) return;
			const retryAfterMs = await dependencies.relay({
				server,
				notice: notice.id,
				...sender,
				text: notice.text,
			});
			if (retryAfterMs === null || tried >= RELAY_TRIES) return;
			await dependencies.wait(
				Math.min(Math.max(retryAfterMs, 1_000), MAX_RELAY_WAIT_MS),
			);
		}
	} catch (error) {
		warnRelay(error);
	}
}

/** Tells the backend of `profileId` what the desktop did with `notice`, under
 * the subscriber its feed named. An answer that does not arrive leaves the
 * backend's wait to end it, and is said here: the backend then reports the
 * notice as unconfirmed. */
async function answerNotice(
	profileId: string,
	notice: DureAgentNoticeV1,
	desktop: Pick<AgentNoticeReceipt, "status" | "reason">,
	answer: ShowNoticeDependencies["answer"],
): Promise<void> {
	await answer(profileId, {
		notice: notice.id,
		subscriber: notice.subscriber,
		status: desktop.status,
		...(desktop.reason ? { reason: desktop.reason } : {}),
	}).catch((error: unknown) => {
		console.warn(
			"[notices] a backend was not told what became of a notice",
			typeof error === "string" ? error : "receipt-failed",
		);
	});
}

/** The sender the app's own admission charges a server's notices to: one
 * budget for each backend other than this computer's. */
function serverNoticeSender(profileId: string): string {
	return `server:${profileId}`;
}

/** Shows one notice of the backend `profileId`, tells that backend what the
 * desktop did with it under the subscriber its feed named, and hands a
 * server agent's notice to this computer's phones meanwhile.
 *
 * A backend other than this computer's own is checked with the app's own
 * rules and budget first (`agent_notice_admit`): the shared text rules, and
 * one sender's budget for the whole server. One it refuses is not shown or
 * handed on, and is answered as rate-limited. */
export async function showBackendNotice(
	profileId: string,
	notice: DureAgentNoticeV1,
	dependencies: ShowNoticeDependencies = defaultDependencies,
): Promise<void> {
	if (profileId !== LOCAL_BACKEND_PROFILE) {
		const admission = await dependencies
			.admit(serverNoticeSender(profileId), notice.text)
			.catch(() => null);
		if (admission?.outcome !== "admitted") {
			await answerNotice(
				profileId,
				notice,
				{ status: "not_sent", reason: "rate_limited" },
				dependencies.answer,
			);
			return;
		}
	}
	const server =
		profileId === LOCAL_BACKEND_PROFILE
			? null
			: await dependencies.serverName(profileId).catch((error: unknown) => {
					warnRelay(error);
					return null;
				});
	const agentId = noticeSenderAgentId(
		await dependencies.profiles(profileId),
		notice,
	);
	// Not awaited before the receipt: the backend waits for it 3 s at most.
	const relayed =
		server === null
			? Promise.resolve()
			: relayToPhones(profileId, server, agentId, notice, dependencies);
	// The app's `message` policy sends nothing to a phone
	// (`NOTIFICATION_POLICY.message.phone`): a backend raises the phones' part.
	const desktop =
		notice.kept && dependencies.inView(notice.kept)
			? { status: "not_sent" as const, reason: "visible" }
			: await dependencies
					.notify(agentId, "message", notice.text, {
						eventId: `notify:${notice.id}`,
						...(server === null ? {} : { server }),
					})
					.then((receipt) => receipt.desktop)
					.catch(() => ({
						status: "failed" as const,
						reason: "dispatch-failed",
					}));
	await answerNotice(profileId, notice, desktop, dependencies.answer);
	await relayed;
}

/** Who hears as the connection to a server's backend opens and ends. */
type ServerConnections = Required<
	Pick<BackendProfileFeed<DureAgentNoticeEventV1>, "opened" | "withdraw">
>;

/** Follows the notices of this computer's backend and of each backend this
 * app's Agents run on, while this window shows the app's alerts, and what
 * conversation each window shows meanwhile. `servers` hears of each backend
 * but this computer's as its feed opens and ends. */
export function installAgentNoticeFeed(
	servers?: ServerConnections,
	subscribe: SubscribeBackendFeed<DureAgentNoticeEventV1> = subscribeDureAgentNotices,
	show: (
		profileId: string,
		notice: DureAgentNoticeV1,
	) => Promise<void> = showBackendNotice,
	followViews: () => () => void = followWindowChatViews,
): () => void {
	const stopViews = followViews();
	const stopFeed = installBackendProfileFeedWatch<DureAgentNoticeEventV1>({
		profiles: noticeProfiles,
		subscribe,
		apply: (profileId, event) => {
			if (event.kind === "notice") void show(profileId, event);
		},
		opened: (profileId) => {
			if (profileId !== LOCAL_BACKEND_PROFILE) servers?.opened(profileId);
		},
		// A notice missed while the feed was closed is not sent again.
		withdraw: (profileId) => {
			if (profileId !== LOCAL_BACKEND_PROFILE) servers?.withdraw(profileId);
		},
	});
	return () => {
		stopFeed();
		stopViews();
	};
}
