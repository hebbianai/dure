// Shows the notices (`dure notify`) that backends admit, in the window that
// shows the app's alerts, and tells each backend what the desktop did with
// each of its notices (#1246 S3 PR 8b). The backend already charged each
// notice to its sender and decided its own phones' part, so neither happens
// here again: the desktop shows it as today's message from an agent, under the
// person's switches and mutes.
//
// This computer's own backend raises its phones' part itself. The phones
// paired with this computer are not a server's, so this window hands a
// server's notice to this computer's backend as well, under the person's name
// for the server: an agent's (PR 8c), and a command's (#1297). That backend
// tells no app of a relayed notice, so none is shown or relayed twice, and it
// takes a command's notice once, whatever names it comes under. A phone that
// is paired with the server too, and has the notice from there, is left out
// (#2247).
// The notifier is told where an agent's notice is kept, and sends the desktop
// none while a window shows that conversation's newest message (#2968). An
// answer to what the person typed (#3242) is in the agent's pane, which hides
// its alert as it hides an approval's.

import { refreshAgentRecovery } from "@/lib/agents/agentRecoveryWaitRuntime";
import { limitNoticeMessage } from "@/lib/agents/accountLimitNotice";
import {
	beginTrackingAgentAlert,
	holdAgentAlertWithdrawal,
	type TrackedAgentAlert,
	type TrackedAlertHandle,
} from "@/lib/agents/agentAlertWithdrawal";
import { agentBackendProfileId, noticeProfiles } from "@/lib/agents/agentBackendProfile";
import { agentNotificationTitle, notifyAgentEvent } from "@/lib/agents/agentAttentionNotifier";
import { agentNotificationsMuted } from "@/lib/agents/agentNotificationMute";
import {
	type BackendProfileFeed,
	installBackendProfileFeedWatch,
	type SubscribeBackendFeed,
} from "@/lib/agents/backendProfileFeedWatch";
import { agentOnHost } from "@/lib/hub/agentOnHost";
import { currentHubAlertRules } from "@/lib/hub/alertRules";
import { agentSeatKey } from "@/lib/hub/sidebarLayout";
import { t } from "@/lib/i18n";
import { resolveSelectedDureBackendRouteAuthority } from "@/lib/ipc/dureBackend";
import { backendProfileIds, listDureBackendProfilesIfAny } from "@/lib/ipc/dureBackendProfiles";
import { resolveDureBackendSshHost } from "@/lib/ipc/dureBackendRoute";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import {
	type DureAgentNoticeEventV1,
	type DureAgentNoticeV1,
	isAnswerNotice,
	isNoticeId,
	subscribeDureAgentNotices,
} from "@/lib/ipc/dureAgentNotices";
import {
	type AgentNoticeReceipt,
	type AlertingHost,
	agentNoticeAdmit,
	agentNoticeReceipt,
	type RelayedAgentNotice,
	relayAgentNotice,
	shownServerName,
} from "@/lib/ipc/notifications";
import { commandMessagesEnabled } from "@/lib/settings/notifyPrefs";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { followWindowChatViews } from "@/lib/team/chatViews";
import { useStore } from "@/store";

/** How often a relay the backend rate-limited is tried in all, and the
 * longest it waits between two tries. The server's one budget lets one
 * through every 20 s, so a burst of a few reaches the phones in about a
 * minute. */
const RELAY_TRIES = 4;
const MAX_RELAY_WAIT_MS = 60_000;

export { noticeProfiles };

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
	return backendProfileIds(profileId, profiles);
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
		.agents.filter((agent) => profileIds.has(agentBackendProfileId(agent)));
	const { agentId, key } = notice.sender;
	const byId = agents.find((agent) => agent.id === agentId);
	if (byId) return byId.id;
	// By its session only when exactly one agent has it, as a notice the app
	// admits itself is placed (`presenterAgentIdForSession`).
	const bySession = agents.filter((agent) => agent.sessionId === key);
	return bySession.length === 1 ? bySession[0].id : null;
}

/** The server a backend runs on, as its notices are shown and relayed. */
interface NoticeServer {
	/** The person's name for it, as the hub takes it (`hub_shown_server_name`:
	 * its first line, without controls or characters nobody sees, cut to 64
	 * code points), so the desktop title and the phone's lines read the same. */
	readonly name: string;
	/** Its Host, whose own phone hub may have told a phone already (#2247). */
	readonly onHost: AlertingHost;
}

type RelayServer = NoticeServer & { readonly profiles: ReadonlySet<string> };

/** The server the backend `profileId` runs on. Null for a backend on this
 * computer, or a server whose name has nothing left. */
export async function noticeServer(
	profileId: string,
	resolveRoute: typeof resolveSelectedDureBackendRouteAuthority = resolveSelectedDureBackendRouteAuthority,
	clean: typeof shownServerName = shownServerName,
): Promise<NoticeServer | null> {
	const route = await resolveRoute(profileId);
	if (route.target.source !== "ssh") return null;
	const host = resolveDureBackendSshHost(
		route,
		useStore.getState().sshHosts,
		(code) => {
			throw new Error(code);
		},
	);
	const name = await clean(host.name);
	return name === null ? null : { name, onHost: { boxId: host.id, profileId } };
}

interface ShowNoticeDependencies {
	admit: typeof agentNoticeAdmit;
	notify: typeof notifyAgentEvent;
	answer: typeof agentNoticeReceipt;
	relay: typeof relayAgentNotice;
	server: (profileId: string) => Promise<NoticeServer | null>;
	profiles: (profileId: string) => Promise<ReadonlySet<string>>;
	wait: (ms: number) => Promise<void>;
	track?: (alert: TrackedAgentAlert) => TrackedAlertHandle;
}

const defaultDependencies: ShowNoticeDependencies = {
	admit: agentNoticeAdmit,
	notify: notifyAgentEvent,
	answer: agentNoticeReceipt,
	relay: relayAgentNotice,
	server: (profileId) => noticeServer(profileId),
	profiles: (profileId) => profilesOfBackend(profileId),
	wait: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
};

/** A code at most: an error here never holds the notice's text. */
function warnRelay(error: unknown): void {
	console.warn(
		"[notices] a server's notice did not reach this computer's phones",
		typeof error === "string" ? error : "relay-failed",
	);
}

/** Whether nobody sent `notice`: a command's (`dure notify` outside an
 * agent). A kept notice, a limit's and a summary's are an agent's, whatever
 * their sender reads as. */
function fromCommand(notice: DureAgentNoticeV1): boolean {
	return (
		notice.sender === null &&
		notice.kept === null &&
		!notice.limit &&
		notice.summaryCount === undefined
	);
}

/** What a relay of `notice` from the backend `profileId` goes under, while
 * one may go: messages from agents are on, and
 * - an agent's goes under the key the phones list it by, with the Host it
 *   runs on, while it is still on that backend and not muted;
 * - a command's goes under its server alone.
 * Null otherwise: so for an agent this app does not list. */
function relayedAs(
	profileId: string,
	server: RelayServer,
	agentId: string | null,
	notice: DureAgentNoticeV1,
): Pick<RelayedAgentNotice, "key" | "onHost"> | null {
	if (!currentHubAlertRules().agentMessages) return null;
	if (fromCommand(notice)) {
		return commandMessagesEnabled(useStore.getState().notifyPrefs, server.profiles)
			? { onHost: server.onHost }
			: null;
	}
	const { agents, projects } = useStore.getState();
	const agent = agents.find(
		(each) => each.id === agentId && agentBackendProfileId(each) === profileId,
	);
	const key = agent && agentSeatKey(agent);
	if (!agent || !isNoticeId(key) || agentNotificationsMuted(agent)) return null;
	const hostIdByProfile = new Map([[profileId, server.onHost.boxId]]);
	return { key, onHost: agentOnHost(agent, projects, hostIdByProfile) };
}

/** Hands a server's notice to this computer's backend for its phones: a
 * server's words are shown only together with its name. An agent's goes
 * under the key the phone lists that agent by, as this app knows it, and is
 * shown under that agent "via" the server. A command's names no agent: that
 * backend keeps its words under the server's name. A server saved under two
 * names is followed twice, and a command's notice is handed on under each:
 * the backend takes it once. Only what the phones would take goes, since
 * each relay spends the server's budget and this computer's: not a muted
 * agent's, not one of an agent this app does not list, and none while
 * messages from agents are off. All of that is read again before each try,
 * so a wait never outlives a mute or a removal. One that cannot be handed
 * over is left: the desktop showed it, and its sender was answered. */
async function relayToPhones(
	profileId: string,
	server: RelayServer,
	agentId: string | null,
	notice: DureAgentNoticeV1,
	dependencies: ShowNoticeDependencies,
): Promise<void> {
	try {
		for (let tried = 1; ; tried += 1) {
			const sender = relayedAs(profileId, server, agentId, notice);
			if (sender === null) return;
			const retryAfterMs = await dependencies.relay({
				server: server.name,
				notice: notice.id,
				...(notice.limit && notice.limit.count > 1 ? { limitCount: notice.limit.count } : {}),
				...(notice.limit ? { limit: notice.limit } : {}),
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

/** The withdrawal descriptor for a backend notice whose matter can settle on
 *  any device, or undefined when the notice has no authoritative read/wait
 *  identity (e.g. a command notice, a multi-agent limit group, or an older
 *  backend's answer notice without a turn count). */
export function trackedNoticeAlert(
	profileId: string,
	agentId: string | null,
	notice: DureAgentNoticeV1,
): TrackedAgentAlert | undefined {
	const eventId = `notify:${notice.id}`;
	if (notice.kept?.seq !== undefined) {
		return {
			kind: notice.summaryCount !== undefined && notice.summaryCount > 1 ? "summary" : "kept",
			eventId,
			profileId,
			organization: notice.kept.organization,
			conversation: notice.kept.conversation,
			seq: notice.kept.seq,
		};
	}
	if (notice.turn && agentId !== null) {
		return {
			kind: "answer",
			eventId,
			agentId,
			terminalEpoch: notice.turn.terminalEpoch,
			turns: notice.turn.turns,
		};
	}
	if (notice.limit?.count === 1 && agentId !== null) {
		return {
			kind: "limit",
			eventId,
			agentId,
			waiting: (notice.limit.waiting ?? 0) > 0,
		};
	}
	return undefined;
}

/** Shows one notice of the backend `profileId`, tells that backend what the
 * desktop did with it under the subscriber its feed named, and hands a
 * server's notice to this computer's phones meanwhile.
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
			: await dependencies.server(profileId).catch((error: unknown) => {
					warnRelay(error);
					return null;
				});
	const profiles = await dependencies.profiles(profileId);
	const agentId = noticeSenderAgentId(profiles, notice);
	const relay = () =>
		server === null
			? Promise.resolve()
			: relayToPhones(profileId, { ...server, profiles }, agentId, notice, dependencies);
	// Not awaited before the receipt: the backend waits for it 3 s at most.
	// An answer goes to the phones only once the desktop said that the person
	// does not look at its agent (#3242), as its own backend sends it.
	const answer = isAnswerNotice(notice);
	const relayed = answer ? undefined : relay();
	// The app's `message` policy sends nothing to a phone
	// (`NOTIFICATION_POLICY.message.phone`): a backend raises the phones' part.
	const count = notice.summaryCount;
	if (notice.limit) refreshAgentRecovery(profileId);
	const limit = notice.limit && limitNoticeMessage(notice.limit);
	const workTitle = limit?.title ?? (limit && !agentId && notice.sender
		? agentNotificationTitle(notice.sender) : undefined);
	const body = limit?.body ?? (count === undefined
			? notice.text
			: count === 1
				? t("notifications.agentMessage.summaryOne")
				: t("notifications.agentMessage.summaryMany", { count }));
	const keptPlace = notice.kept
		? {
				organization: notice.kept.organization,
				conversation: notice.kept.conversation,
				...(notice.kept.thread === undefined ? {} : { thread: notice.kept.thread }),
			}
		: undefined;
	const alert = trackedNoticeAlert(profileId, agentId, notice);
	const tracked = alert ? (dependencies.track ?? beginTrackingAgentAlert)(alert) : undefined;
	const desktop = await dependencies
		.notify(workTitle ? null : agentId, "message", body, {
			...(workTitle ? { workTitle } : {}),
			eventId: `notify:${notice.id}`,
			...(server === null ? {} : { server: server.name }),
			...(keptPlace ? { kept: keptPlace } : {}),
			...(answer ? { inPane: true } : {}),
		})
		.then((receipt) => receipt.desktop)
		.catch(() => ({ status: "failed" as const, reason: "dispatch-failed" }));
	tracked?.finish(desktop.status === "shown");
	await answerNotice(profileId, notice, desktop, dependencies.answer);
	const seen = desktop.status === "not_sent" && desktop.reason === "visible";
	await (relayed ?? (seen ? undefined : relay()));
}

/** Who hears as the connection to a server's backend opens and ends. */
type ServerConnections = Required<
	Pick<BackendProfileFeed<DureAgentNoticeEventV1>, "opened" | "withdraw">
>;

/** Follows the notices of this computer's backend and of each backend this
 * app's Agents run on, and the windows' views, while this window shows the
 * app's alerts. `servers` hears of each backend but this computer's as its
 * feed opens and ends. */
export function installAgentNoticeFeed(
	servers?: ServerConnections,
	subscribe: SubscribeBackendFeed<DureAgentNoticeEventV1> = subscribeDureAgentNotices,
	show: (
		profileId: string,
		notice: DureAgentNoticeV1,
	) => Promise<void> = showBackendNotice,
	followViews: () => () => void = followWindowChatViews,
): () => void {
	const releaseWithdrawal = holdAgentAlertWithdrawal();
	const stopViews = followViews();
	const work = directConversations();
	const stopFeed = installBackendProfileFeedWatch<DureAgentNoticeEventV1>({
		// Work remembers a server even if the desktop has no agent on it.
		// Its source list already checks the saved connections and aliases.
		profiles(state) {
			return noticeProfiles(state, work.getState().sources);
		},
		onProfilesChanged: work.subscribe,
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
		releaseWithdrawal();
	};
}
