// What a switch that keeps a conversation does to the accounts of a provider
// that finds a conversation by its account (#2046): an account from before
// accounts shared conversations starts to, once the person agreed. The
// backend owns the change and says which accounts still need it.
import { freshCredentialSwitchEligibility } from "@/lib/agents/freshCredentialSwitch";
import { agentCredentialReferenceId } from "@/lib/agents/agentLaunchCredential";
import { agentRuntimeTransitionBackendProfileId } from "@/lib/agents/agentRuntimeProfileSwitch";
import { PROVIDERS } from "@/lib/agents/providerCatalog";
import { t } from "@/lib/i18n";
import {
	createAccountRecoveryClient,
	type OwnConversations,
} from "@/lib/ipc/dureAccountRecovery";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { useStore } from "@/store";
import type { Agent } from "@/types";
import {
	isSharingRefusal,
	SHARING_NOT_AGREED,
	sharingRefusalSentence,
} from "../../../cli/lib/contracts/conversation-sharing-refusal.mjs";

/** An account a switch changes, and what it keeps to itself. */
export interface AccountToShare {
	readonly accountId: string;
	/** The folder that holds its old conversation folders as they were. */
	readonly keptFolder: string;
	/** Files that will be in that folder only. Never a conversation. */
	readonly staysBehind: number;
}

/** The accounts among `own` that a switch from `source` to `target` changes;
 * the provider's own login (null) never does. */
export function accountsToShare(
	own: readonly OwnConversations[],
	source: string | null,
	target: string | null,
): AccountToShare[] {
	return own
		.filter(
			({ profile }) =>
				profile.referenceId === source || profile.referenceId === target,
		)
		.map(({ profile, keptFolder, staysBehind }) => ({
			accountId: profile.referenceId,
			keptFolder,
			staysBehind,
		}));
}

/** A switch that would change an account nobody agreed to yet. Its message
 * starts with the code, which also crosses to another window. */
export class AccountSharingNotAgreedError extends Error {
	readonly code = SHARING_NOT_AGREED;
	constructor() {
		super(`${SHARING_NOT_AGREED}: ${t("agents.accountSharing.notAgreed")}`);
		this.name = "AccountSharingNotAgreedError";
	}
}

/** The backend predates sharing: it keeps each conversation on its account. */
class AccountSharingUnsupportedError extends Error {
	constructor() {
		super(t("agents.accountSharing.unsupported"));
		this.name = "AccountSharingUnsupportedError";
	}
}

/** Reads which accounts a switch of `agent` to `target` would change. None for
 * a provider that finds its conversations anywhere, and for an agent that has
 * no conversation to keep. */
export async function readAccountsToShare(
	agent: Agent,
	target: string | null,
	client: typeof createAccountRecoveryClient = createAccountRecoveryClient,
): Promise<AccountToShare[]> {
	if (!PROVIDERS[agent.provider].accountsThroughDure) return [];
	const state = useStore.getState();
	const binding = agent.runtimeBinding;
	const runtime =
		binding?.runtime === "hmux_managed_v1"
			? state.sessionAgentRuntimeState[binding.sessionId]
			: undefined;
	if (freshCredentialSwitchEligibility(agent, runtime).eligible) return [];
	const profileId = agentRuntimeTransitionBackendProfileId(
		agent,
		state.projects.find((project) => project.id === agent.projectId),
	);
	if (!profileId) return [];
	const { ownConversations } = await client(profileId).get(agent.provider);
	if (!ownConversations) throw new AccountSharingUnsupportedError();
	return accountsToShare(
		ownConversations,
		agentCredentialReferenceId(agent) ?? null,
		target,
	);
}

function sharingCode(error: unknown): string | undefined {
	const code =
		error && typeof error === "object" && "code" in error
			? error.code
			: undefined;
	if (isSharingRefusal(code)) return String(code);
	const text = error instanceof Error ? error.message : String(error);
	return text
		.split(/[^a-z_]+/)
		.find((word) => word !== "" && isSharingRefusal(word));
}

/** Whether a switch was refused because nobody agreed to share yet. */
export function isSharingNotAgreed(error: unknown): boolean {
	return sharingCode(error) === SHARING_NOT_AGREED;
}

const FAILURES: Readonly<Record<string, string>> = {
	[SHARING_NOT_AGREED]: "agents.accountSharing.notAgreed",
	account_conversations_conflict: "agents.accountSharing.failed.conflict",
	account_conversations_in_use: "agents.accountSharing.failed.inUse",
	account_conversations_no_space: "agents.accountSharing.failed.noSpace",
	account_conversations_other_disk: "agents.accountSharing.failed.disk",
	account_conversations_unsupported: "agents.accountSharing.failed.disk",
	account_conversation_missing: "agents.accountSharing.failed.missing",
};

/** A refused sharing in the person's language, with the backend's own
 * sentence where it says more: which conversation, or how much room. Undefined
 * for any other failure. */
export function sharingFailure(
	error: unknown,
): { readonly text: string; readonly detail?: string } | undefined {
	const code = sharingCode(error);
	if (!code) return undefined;
	const text = t(FAILURES[code] ?? "agents.accountSharing.failed.other");
	// Only the backend's own refusal carries one; a code in a text does not.
	const detail =
		error instanceof DureBackendRequestError && code !== SHARING_NOT_AGREED
			? sharingRefusalSentence(error)
			: undefined;
	// A refusal without a sentence repeats its code.
	return { text, ...(detail && detail !== code ? { detail } : {}) };
}
