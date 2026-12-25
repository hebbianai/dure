import {
	ProviderCredentialUnsupportedError,
	providerSupportsAccountProfiles,
} from "@/lib/agents/providerCredentials";
import {
	accountOfLoginId,
	registeredLoginChoice,
} from "@/lib/agents/registeredLoginAccounts";
import { t } from "@/lib/i18n";
import type {
	AccountProfile,
	Agent,
	AgentRuntimeBindingV1,
	Project,
	Provider,
	TerminalEnvironment,
} from "@/types";

export class AgentLaunchCredentialUnavailableError extends Error {
	readonly code = "agent_launch_credential_unavailable";

	constructor(
		readonly provider: Provider,
		readonly credentialId: string,
	) {
		super(
			`credential reference is unavailable for ${provider}: ${credentialId}`,
		);
		this.name = "AgentLaunchCredentialUnavailableError";
	}
}

export interface AgentLaunchCredentialSelection {
	/** A managed launch is pinned even when the provider default is selected. */
	accountId?: string | null;
	/** Non-secret credential reference copied into the managed Host binding. */
	credentialId?: string;
	account?: AccountProfile;
}

/** Returns the credential reference committed to an Agent runtime. New
 * runtimes own this fact in executionProfile; the remaining fields are the
 * persisted compatibility projection for panes created before that field
 * existed. An explicit provider_default always wins over stale legacy data. */
export function agentCredentialReferenceId(
	agent: Pick<
		Agent,
		"executionProfile" | "runtimeBinding" | "credentialId" | "accountId"
	>,
): string | undefined {
	if (agent.executionProfile?.kind === "provider_default") return undefined;
	if (agent.executionProfile?.kind === "credential_reference") {
		return agent.executionProfile.reference_id;
	}
	const bindingCredentialId =
		agent.runtimeBinding?.runtime === "hmux_managed_v1"
			? agent.runtimeBinding.credentialId
			: undefined;
	return (
		bindingCredentialId ??
		agent.credentialId ??
		(typeof agent.accountId === "string" ? agent.accountId : undefined)
	);
}

/** The label of the account an agent runs on: its login's, as `label`
 * names it; "Default" for its provider's own login; none for an agent that
 * recorded neither, since unknown is not the default. */
export function agentAccountLabel(
	agent: Parameters<typeof agentCredentialReferenceId>[0],
	label: (referenceId: string) => string,
): string | undefined {
	const reference = agentCredentialReferenceId(agent);
	if (reference !== undefined) return label(reference);
	return agent.executionProfile?.kind === "provider_default"
		? t("common.default")
		: undefined;
}

/** The queued account switch an Agent's account control draws, if any. A
 * launch-settings change that keeps the current account is not an account
 * switch. */
export function pendingAccountSwitch(
	agent: Pick<Agent, "runtimeBinding" | "pendingCredentialSwitch">,
) {
	const pending = agent.pendingCredentialSwitch;
	if (agent.runtimeBinding?.runtime !== "hmux_managed_v1" || !pending) {
		return undefined;
	}
	return !pending.targetLaunchSelection ||
		pending.targetCredentialId !== pending.sourceCredentialId
		? pending
		: undefined;
}

/**
 * Resolve the initial account once, before worktree or provider side effects.
 *
 * `requestedAccountId=undefined` snapshots the provider's active account for
 * legacy callers. `null` explicitly pins the provider default. The returned
 * selection never follows a later global-account change, because a running
 * provider process cannot change credentials without a safe replacement.
 */
export function resolveAgentLaunchCredential(input: {
	provider: Provider;
	requestedAccountId?: string | null;
	activeAccountId?: string;
	accounts: readonly AccountProfile[];
}): AgentLaunchCredentialSelection {
	if (!providerSupportsAccountProfiles(input.provider)) {
		if (typeof input.requestedAccountId === "string") {
			throw new ProviderCredentialUnsupportedError(input.provider);
		}
		return {};
	}

	const credentialId =
		input.requestedAccountId === undefined
			? input.activeAccountId
			: (input.requestedAccountId ?? undefined);
	if (!credentialId) return { accountId: null };

	const account = input.accounts.find(
		(candidate) =>
			candidate.id === credentialId && candidate.provider === input.provider,
	);
	if (!account) {
		throw new AgentLaunchCredentialUnavailableError(
			input.provider,
			credentialId,
		);
	}
	return {
		accountId: account.id,
		credentialId: account.id,
		account,
	};
}

/** Initial dialog value. Stale persisted active pointers fail safe to default. */
export function initialAgentLaunchAccountId(
	provider: Provider,
	accounts: readonly AccountProfile[],
	activeAccountId?: string,
): string | null {
	if (!providerSupportsAccountProfiles(provider) || !activeAccountId) {
		return null;
	}
	return accounts.some(
		(account) =>
			account.id === activeAccountId && account.provider === provider,
	)
		? activeAccountId
		: null;
}

/** Pure registration builder: the Agent and managed binding receive one exact
 * launch selection, so later global-account changes cannot split their truth. */
/** Initial runtime binding for a newly registered agent on this project.
 * Local and ssh both ride the managed Hmux runtime — the single authority for
 * this literal (registration, fork, and adoption all build it here). A project
 * without a resolvable host gets no binding and fails visibly at spawn. */
export function initialAgentRuntimeBinding(input: {
	project: Project;
	sessionId: string;
	credentialId?: string;
}): AgentRuntimeBindingV1 | undefined {
	const credential = input.credentialId
		? { credentialId: input.credentialId }
		: {};
	if (input.project.kind === "local") {
		return {
			schemaVersion: 1,
			runtime: "hmux_managed_v1",
			source: "local",
			hostId: "local",
			sessionId: input.sessionId,
			workspaceId: input.project.id,
			createIdempotencyKey: input.sessionId,
			...credential,
		};
	}
	return input.project.sshHostId
		? {
				schemaVersion: 1,
				runtime: "hmux_managed_v1",
				source: "ssh",
				hostId: input.project.sshHostId,
				sessionId: input.sessionId,
				workspaceId: input.project.id,
				createIdempotencyKey: input.sessionId,
				commandBridgeNonce: `bridge_${input.sessionId}`,
				...credential,
			}
		: undefined;
}

export function buildInitialAgentRegistration(input: {
	id: string;
	name: string;
	provider: Provider;
	project: Project;
	worktreePath: string;
	branch: string;
	terminalEnv?: TerminalEnvironment;
	credential: AgentLaunchCredentialSelection;
	/** 권한 확인 건너뛰기 — undefined면 전역 설정을 따른다 */
	skipPermissions?: boolean;
	/** An SSH Agent's launch features (`sshAgentLaunchFeatures`). */
	launchFeatures?: readonly string[];
}): Agent {
	const credential = input.credential.credentialId
		? { credentialId: input.credential.credentialId }
		: {};
	return {
		id: input.id,
		name: input.name,
		provider: input.provider,
		projectId: input.project.id,
		worktreePath: input.worktreePath,
		branch: input.branch,
		sessionId: input.id,
		sessionKind: input.project.kind === "local" ? "pty" : "ssh",
		skipPermissions: input.skipPermissions,
		runtimeBinding: initialAgentRuntimeBinding({
			project: input.project,
			sessionId: input.id,
			credentialId: input.credential.credentialId,
		}),
		started: false,
		terminalEnv: input.terminalEnv,
		...(input.launchFeatures?.length
			? { launchFeatures: input.launchFeatures }
			: {}),
		...(input.credential.accountId !== undefined
			? { accountId: input.credential.accountId }
			: {}),
		...credential,
	};
}

/** The accounts a login is named among: this computer's, with their
 * folders, so a login that goes by its folder's name is found. */
type NamedAccounts = readonly Pick<
	AccountProfile,
	"id" | "name" | "provider" | "dir"
>[];

/** The name of the account a credential reference names, as menus show it:
 * the provider's own login for `null`. An account this app does not list
 * goes by its ID. A reference alone does not say whose computer its folder
 * is on, so only an ID names an account here (`agentAccountName` knows). */
export function credentialAccountName(
	reference: string | null,
	accounts: readonly Pick<AccountProfile, "id" | "name">[],
): string {
	if (reference === null) return t("agents.account.defaultCli");
	return accounts.find(({ id }) => id === reference)?.name ?? reference;
}

/** The one of `accounts` a login of the provider is: the account with that ID
 * or, for a login that goes by its folder's name, the one account that uses
 * that folder (`accountOfLoginId`). What acts on the login goes on naming it
 * by `referenceId`: its backend reads the account's own ID as another login.
 *
 * `serverLogins`: the logins are a remote backend's own
 * (`agentUsesBackendLogins`). Its folders are not this computer's, so only
 * the account with that very ID is one. */
export function loginAccount<
	Account extends Pick<AccountProfile, "id" | "provider" | "dir">,
>(
	provider: Provider,
	referenceId: string,
	accounts: readonly Account[],
	serverLogins: boolean,
): Account | undefined {
	const own = accounts.filter((account) => account.provider === provider);
	return serverLogins
		? own.find(({ id }) => id === referenceId)
		: accountOfLoginId(own, referenceId);
}

/** A login's name as plain text, for a sentence or for a phone, which shows
 * it as sent: never a screen's words for an unnamed login (`loginLabel` has
 * those). It is its account's (`loginAccount`). A login no account lists is
 * still nobody else's: it goes by its registration's name where its ID names
 * a folder ("team" for `claude-team`), else, or on a remote backend, by its
 * ID. */
export function loginPlainName(
	provider: Provider,
	referenceId: string,
	accounts: NamedAccounts,
	serverLogins: boolean,
): string {
	const account = loginAccount(provider, referenceId, accounts, serverLogins);
	if (account) return account.name;
	if (serverLogins) return referenceId;
	const registered = registeredLoginChoice(provider, referenceId);
	return registered.unnamed ? referenceId : registered.name;
}

/** The name of the account an Agent runs on, as its notes say it
 * (`loginPlainName`); undefined for the provider's own login. */
export function agentAccountName(
	agent: Pick<
		Agent,
		| "provider"
		| "executionProfile"
		| "runtimeBinding"
		| "credentialId"
		| "accountId"
	>,
	accounts: NamedAccounts,
	serverLogins: boolean,
): string | undefined {
	const referenceId = agentCredentialReferenceId(agent);
	return referenceId === undefined
		? undefined
		: loginPlainName(agent.provider, referenceId, accounts, serverLogins);
}
