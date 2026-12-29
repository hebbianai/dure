import { DURABLE_APP_STORE_NAME } from "@/lib/persistence/durableAppStoreName";
import {
	createReferenceAwareLocalStorage,
	isReadOnlyTauriWindow,
} from "@/lib/persistence/persistStorage";
import { pageWork } from "@/lib/workspace/performance/pageWork";
import {
	publishDurableStoreChanged,
	subscribeDurableStoreChanged,
} from "@/lib/workspace/window/durableStoreBroadcast";
import {
	type AgentChatSubmission,
	type AgentChatSubmissionStore,
	agentChatSubmissionKey,
	normalizeAgentChatSubmissions,
	parseAgentChatSubmission,
} from "./agentChatSubmission";

export const DURABLE_CHAT_SUBMISSIONS_STORE_NAME =
	"agent-ide-chat-submissions";
const CHAT_SUBMISSIONS_STORE_VERSION = 1;

export type PersistedChatSubmissionsState = {
	chatSubmissions: Record<string, AgentChatSubmission>;
};

export const durableChatSubmissionsStorage =
	createReferenceAwareLocalStorage<PersistedChatSubmissionsState>({
		onCommitted: (name) => void publishDurableStoreChanged(name),
	});

/** Reads pre-separation chat submissions left in `agent-ide` on upgrade. */
function readLegacyChatSubmissions(): Record<string, AgentChatSubmission> {
	try {
		if (typeof localStorage === "undefined") return {};
		const raw = localStorage.getItem(DURABLE_APP_STORE_NAME);
		if (!raw) return {};
		const parsed = JSON.parse(raw) as {
			state?: { chatSubmissions?: unknown };
		};
		return normalizeAgentChatSubmissions(parsed?.state?.chatSubmissions);
	} catch {
		return {};
	}
}

let legacyChatSubmissionsChecked = false;

/** Eagerly copies any non-empty legacy `agent-ide.state.chatSubmissions` into
 * `agent-ide-chat-submissions` before a `agent-ide` write strips the legacy
 * field. Safe across concurrent upgrading windows and read-only windows. */
export async function migrateLegacyChatSubmissionsIfNeeded(): Promise<boolean> {
	if (isReadOnlyTauriWindow()) {
		legacyChatSubmissionsChecked = true;
		return false;
	}
	if (
		typeof localStorage !== "undefined" &&
		localStorage.getItem(DURABLE_CHAT_SUBMISSIONS_STORE_NAME) !== null
	) {
		legacyChatSubmissionsChecked = true;
		return false;
	}
	const legacy = readLegacyChatSubmissions();
	if (Object.keys(legacy).length === 0) {
		legacyChatSubmissionsChecked = true;
		return false;
	}
	const migrated = await durableChatSubmissionsStorage.transact(
		DURABLE_CHAT_SUBMISSIONS_STORE_NAME,
		(current) => {
			if (current !== null) return { value: current, result: false };
			return {
				value: {
					version: CHAT_SUBMISSIONS_STORE_VERSION,
					state: { chatSubmissions: legacy },
				},
				result: true,
			};
		},
	);
	legacyChatSubmissionsChecked = true;
	return migrated;
}

function submissionsFrom(
	current: { readonly state: PersistedChatSubmissionsState } | null,
): Record<string, AgentChatSubmission> {
	if (current === null) return {};
	return normalizeAgentChatSubmissions(current.state?.chatSubmissions);
}

/** Every conversation's retained inputs in the dedicated submission store. */
const retainedInputs = (
	current: { readonly state: PersistedChatSubmissionsState } | null,
): AgentChatSubmission[] => Object.values(submissionsFrom(current));

/** Uses the shared cross-window writer authority in its own tiny store key so
 * chat sends never rewrite the full `agent-ide` workspace blob. */
export const agentChatSubmissionStore: AgentChatSubmissionStore = {
	subscribe: (onChanged) =>
		subscribeDurableStoreChanged(
			DURABLE_CHAT_SUBMISSIONS_STORE_NAME,
			onChanged,
			undefined,
			true,
		),
	async list(agentId, interactionSessionId) {
		pageWork.counts["read.chatSubmissions"]++;
		// Check legacy `agent-ide` at most once per realm when the dedicated store
		// does not exist yet so repeated `list()` calls never re-parse `agent-ide`.
		if (!legacyChatSubmissionsChecked && typeof localStorage !== "undefined") {
			if (localStorage.getItem(DURABLE_CHAT_SUBMISSIONS_STORE_NAME) !== null) {
				legacyChatSubmissionsChecked = true;
			} else {
				await migrateLegacyChatSubmissionsIfNeeded();
			}
		}
		const inputs = await durableChatSubmissionsStorage.query(
			DURABLE_CHAT_SUBMISSIONS_STORE_NAME,
			retainedInputs,
		);
		return inputs.filter(
			(input) =>
				input.agentId === agentId &&
				input.request.interactionSessionId === interactionSessionId,
		);
	},
	async put(input) {
		await write(input, false);
	},
	async remove(input) {
		await write(input, true);
	},
};

async function write(
	input: AgentChatSubmission,
	remove: boolean,
): Promise<void> {
	const parsed = parseAgentChatSubmission(input);
	if (!parsed) throw new Error("agent_chat_submission_invalid");
	await durableChatSubmissionsStorage.transact(
		DURABLE_CHAT_SUBMISSIONS_STORE_NAME,
		(current) => {
			const chatSubmissions = {
				...(current === null
					? readLegacyChatSubmissions()
					: submissionsFrom(current)),
			};
			const key = agentChatSubmissionKey(parsed);
			const prior = chatSubmissions[key];
			if (prior && JSON.stringify(prior) !== JSON.stringify(parsed))
				throw new Error("agent_chat_submission_conflict");
			if (remove) delete chatSubmissions[key];
			else chatSubmissions[key] = parsed;
			return {
				value: {
					version: CHAT_SUBMISSIONS_STORE_VERSION,
					state: { chatSubmissions },
				},
				result: undefined,
			};
		},
	);
}
