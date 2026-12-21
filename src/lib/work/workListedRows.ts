// Work's rows as the places outside Work's screen list them (#3098): the
// menu bar item and the quick message box. Read outside React from the app's
// stores, in Work's order, each named as Work names it, so both list the
// same rows the same way.
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { followWaitingCount } from "@/lib/agents/waitingCount";
import {
	conversationPresentationRevision,
	subscribeConversationPresentation,
} from "@/lib/agents/chat/conversationPresentationState";
import { readNeedsPerson } from "@/lib/agents/needsPersonFacts";
import { agentRelationsOfState } from "@/lib/agents/relations/agentRelationFacts";
import { currentLang, t } from "@/lib/i18n";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { directConversations, watchDirectConversations } from "@/lib/team/direct/appDirectConversations";
import { useTeamUnread } from "@/lib/team/teamUnreadStore";
import type { WorkRowPlace } from "@/lib/work/conversationList";
import { unreadAsCounted } from "@/lib/work/unreadAsCounted";
import type { WorkConversationPlace } from "@/lib/work/workConversationStore";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { readWorkConversationList, readWorkRowName } from "@/lib/work/workRows";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** One of Work's rows, as a list outside Work's screen shows it. */
export interface WorkListedRow extends WorkRowPlace {
	provider?: string;
	/** Unread words, a question still open, or a question or approval in the
	 * agent's own dialog: one mark for all. */
	waits: boolean;
	/** Where its backend keeps the person's conversation with it, once there
	 * is one. */
	place?: WorkConversationPlace;
	/** The app's agent, when the app runs it. */
	agentId?: string;
	/** The backend it is on, as a direct conversation's source names it. */
	profile: string;
	/** The agent has written to the person: the row has a conversation. */
	written: boolean;
	/** The app's agent, when the app runs it. */
	app?: Agent;
}

export interface WorkListedRows {
	/** Work's rows from the top, as many as were asked for. */
	rows: readonly WorkListedRow[];
	/** How many of all Work's rows wait. */
	waiting: number;
}

/** What was last read, by how many rows were asked for. */
const listed = new Map<number, { inputs: readonly unknown[]; rows: WorkListedRows }>();

/** The first `limit` of Work's rows and how many of all of them wait. The
 * rows are read again only when something they are made of changed: the
 * agents' facts change with every terminal output. Only those asked for are
 * named. */
export function readWorkListedRows(limit = Number.POSITIVE_INFINITY): WorkListedRows {
	const state = useStore.getState();
	const direct = directConversations();
	// The conversations list rests while no window is seen, when these are
	// looked at, and the app's count does not: the dots read the count's
	// unread.
	const { unreadFrom } = useTeamUnread.getState();
	const inputs = [
		state.agents,
		agentRelationsOfState(state),
		readNeedsPerson(),
		useAgentAttention.getState().displayStates,
		state.sessionActivity,
		state.sessionTitle,
		state.sessionCwd,
		conversationPresentationRevision(),
		direct.getState(),
		unreadFrom,
		// The agent New just started, which Work lists first.
		useWorkNewStore.getState().started,
		currentLang(),
	];
	const last = listed.get(limit);
	if (last && inputs.every((input, index) => input === last.inputs[index])) return last.rows;
	const list = readWorkConversationList(unreadAsCounted(direct.getState().rows, unreadFrom));
	const { sources } = direct.getState();
	const computerOf = (profile: string) =>
		profile === LOCAL_BACKEND_PROFILE
			? t("common.backend.thisComputer")
			: (sources.find((source) => source.profile === profile)?.server ?? t("common.remote"));
	const rows = list.rows.slice(0, limit).map((row): WorkListedRow => {
		const profile = row.agent?.profile ?? row.direct?.source.profile ?? LOCAL_BACKEND_PROFILE;
		const organization = row.direct && direct.workspaceOf(row.direct.source.profile)?.organization;
		const app = row.agent?.app;
		return {
			key: row.key,
			name: readWorkRowName(row),
			computer: row.direct?.source.server ?? computerOf(profile),
			profile,
			written: row.direct !== undefined,
			...(app
				? {
						provider: app.provider,
						agentId: app.id,
						agent: { name: app.name, branch: app.branch, worktreePath: app.worktreePath },
						app,
					}
				: {}),
			waits: row.waits,
			...(row.direct && organization ? { place: { organization, conversation: row.direct.conversation } } : {}),
		};
	});
	const read = { rows, waiting: list.rows.filter((row) => row.waits).length };
	listed.set(limit, { inputs, rows: read });
	return read;
}

/** Calls `changed` whenever what Work's rows are made of, and the app's
 * count of what waits, may have changed. Holds the conversations list's
 * watch, which keeps the person's conversations on every backend current
 * while a window is seen, until the returned function is called. */
export function followWorkListedRows(changed: () => void): () => void {
	const stops = [
		// The needs-person facts and the unread the rows' marks read.
		followWaitingCount(changed),
		useStore.subscribe((state, previous) => {
			if (
				state.agents !== previous.agents ||
				state.layouts !== previous.layouts ||
				state.spaces !== previous.spaces ||
				state.sessionActivity !== previous.sessionActivity ||
				state.sessionTitle !== previous.sessionTitle ||
				state.sessionCwd !== previous.sessionCwd
			) {
				changed();
			}
		}),
		useAgentAttention.subscribe((state, previous) => {
			if (state.displayStates !== previous.displayStates || state.recoveryWaits !== previous.recoveryWaits) {
				changed();
			}
		}),
		useWorkNewStore.subscribe((state, previous) => {
			if (state.started !== previous.started) changed();
		}),
		subscribeConversationPresentation(changed),
		directConversations().subscribe(changed),
		watchDirectConversations(),
	];
	return () => {
		for (const stop of stops) stop();
	};
}
