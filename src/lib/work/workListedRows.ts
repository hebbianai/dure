// Work's rows as the places outside Work's screen list them (#3098): the
// menu bar item and the quick message box. Read outside React from the app's
// stores, as Work shows them and named as Work names them, so both list the
// same rows the same way.
import { listedDisplayStates, useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { followWaitingCount } from "@/lib/agents/waitingCount";
import {
	conversationPresentationRevision,
	subscribeConversationPresentation,
} from "@/lib/agents/chat/conversationPresentationState";
import { readNeedsPerson } from "@/lib/agents/needsPersonFacts";
import { agentRelationsOfState } from "@/lib/agents/relations/agentRelationFacts";
import { currentLang, t } from "@/lib/i18n";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { useTeamUnread } from "@/lib/team/teamUnreadStore";
import { type NamedWorkRow, type WorkConversationRow, workRowProvider } from "@/lib/work/conversationList";
import { useFailedStarts } from "@/lib/work/failedStartStore";
import { unreadAsCounted } from "@/lib/work/unreadAsCounted";
import type { WorkConversationPlace } from "@/lib/work/workConversationStore";
import { useWorkListChoices } from "@/lib/work/workListStore";
import { startedRowKey, useWorkNewStore } from "@/lib/work/workNewStore";
import { readWorkConversationList, readWorkRowName } from "@/lib/work/workRows";
import {
	organizeWorkRows,
	repositoryProject,
	rowChoices,
	type WorkListChoices,
	type WorkRowProject,
} from "@/lib/work/workSections";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** One of Work's rows, as a list outside Work's screen shows it. */
export interface WorkListedRow extends NamedWorkRow {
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

/** Work's rows in the order the places outside Work's screen list them, each
 * with whether it waits: as Work shows them (`organizeWorkRows`), what waits
 * or the person marked unread first, then the groups, without the rows the
 * person hid; and the conversation New has just started (`startedKey`)
 * before all, as Work's list puts it. A row marked unread waits, as its row
 * in Work shows it. */
export function workRowsAsShown<R extends WorkConversationRow>(
	list: { rows: readonly R[]; every: readonly R[] },
	choices: WorkListChoices,
	projectOf: (row: R) => WorkRowProject | undefined,
	startedKey: string | undefined,
): { row: R; waits: boolean }[] {
	const { rows } = organizeWorkRows(list, choices, projectOf);
	return [...rows.filter((row) => row.key === startedKey), ...rows.filter((row) => row.key !== startedKey)].map(
		(row) => ({ row, waits: row.waits || rowChoices(row, choices).markedUnread }),
	);
}

/** What was last read, by how many rows were asked for. */
const listed = new Map<number, { inputs: readonly unknown[]; rows: WorkListedRows }>();

/** The first `limit` of Work's rows as Work shows them, and how many of all
 * of them wait. A row is its row key, the backend and the agent or
 * conversation, never an agent's id alone: two backends can run agents of
 * one id (#3259). The rows are read again only when something they are made
 * of changed: the agents' facts change with every terminal output. Only
 * those asked for are named. */
export function readWorkListedRows(limit = Number.POSITIVE_INFINITY): WorkListedRows {
	const state = useStore.getState();
	const direct = directConversations();
	// The conversations list rests while no window is seen, when these are
	// looked at, and the app's count does not: the dots read the count's
	// unread.
	const { unreadFrom, teammateQuestions } = useTeamUnread.getState();
	const choices = useWorkListChoices.getState();
	const inputs = [
		state.agents,
		state.pinnedPanes,
		state.projects,
		// The rows the person hid, marked unread or put in a section.
		choices,
		agentRelationsOfState(state),
		readNeedsPerson(),
		listedDisplayStates(useAgentAttention.getState()),
		state.sessionActivity,
		state.sessionTitle,
		state.sessionCwd,
		conversationPresentationRevision(),
		direct.getState(),
		unreadFrom,
		teammateQuestions,
		// The agent New just started, which Work lists first.
		useWorkNewStore.getState().started,
		useFailedStarts.getState().starts,
		useFailedStarts.getState().waits,
		currentLang(),
	];
	const last = listed.get(limit);
	if (last && inputs.every((input, index) => input === last.inputs[index])) return last.rows;
	const shown = workRowsAsShown(
		readWorkConversationList(unreadAsCounted(direct.getState().rows, unreadFrom)),
		choices,
		(row) => repositoryProject(state.projects, row.agent?.app.projectId),
		startedRowKey(useWorkNewStore.getState()),
	);
	const { sources } = direct.getState();
	const computerOf = (profile: string) =>
		profile === LOCAL_BACKEND_PROFILE
			? t("common.backend.thisComputer")
			: (sources.find((source) => source.profile === profile)?.server ?? t("common.remote"));
	const rows = shown.slice(0, limit).map(({ row, waits }): WorkListedRow => {
		const profile = row.agent?.profile ?? row.direct?.source.profile ?? row.child?.profile ?? LOCAL_BACKEND_PROFILE;
		const organization = row.direct && direct.workspaceOf(row.direct.source.profile)?.organization;
		const app = row.agent?.app;
		const provider = workRowProvider(row);
		return {
			key: row.key,
			name: readWorkRowName(row),
			computer: row.direct?.source.server ?? computerOf(profile),
			profile,
			written: row.direct !== undefined,
			...(provider ? { provider } : {}),
			...(app
				? {
						agentId: app.id,
						agent: { name: app.name, branch: app.branch, worktreePath: app.worktreePath },
						app,
					}
				: {}),
			waits,
			...(row.direct && organization ? { place: { organization, conversation: row.direct.conversation } } : {}),
		};
	});
	const read = { rows, waiting: shown.filter(({ waits }) => waits).length };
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
				state.pinnedPanes !== previous.pinnedPanes ||
				state.projects !== previous.projects ||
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
			if (
				state.displayStates !== previous.displayStates ||
				state.restingSince !== previous.restingSince ||
				state.restingAfterFailure !== previous.restingAfterFailure ||
				state.recoveryUnknown !== previous.recoveryUnknown ||
				state.recoveryWaits !== previous.recoveryWaits
			) {
				changed();
			}
		}),
		useWorkNewStore.subscribe((state, previous) => {
			if (state.started !== previous.started) changed();
		}),
		// followWaitingCount already reports changes to hidden rows.
		useWorkListChoices.subscribe((state, previous) => {
			if (state.hidden === previous.hidden) changed();
		}),
		subscribeConversationPresentation(changed),
	];
	return () => {
		for (const stop of stops) stop();
	};
}
