import {
	AgentLaunchCredentialUnavailableError,
	resolveAgentLaunchCredential,
} from "@/lib/agents/agentLaunchCredential";
import {
	ACTIVE_PROVIDER_IDS,
	providerAccountDirectoryName,
} from "@/lib/agents/providers";
import { resolveSelectedDureBackendRouteAuthority } from "@/lib/ipc/dureBackend";
import {
	isDureBackendProfileIdV1,
	isDureDomainIdV1,
} from "@/lib/ipc/dureProtocolIdentity";
import {
	type DureProviderCredentialProfileRegistrationV1,
	registerDureProviderCredentialProfile,
	validateCredentialProfileRegistration,
} from "@/lib/ipc/dureProviderCredentialProfile";
import { useStore } from "@/store";
import type { AccountProfile, Provider } from "@/types";

export interface AccountSelectionState {
	accounts: readonly AccountProfile[];
	activeAccounts: Partial<Record<Provider, string>>;
}

export function launchAccountRegistration(
	account: Pick<AccountProfile, "id" | "provider" | "dir">,
): DureProviderCredentialProfileRegistrationV1 {
	return {
		providerId: account.provider,
		referenceId: account.id,
		profileDirectoryName: providerAccountDirectoryName(account),
	};
}

type AccountDecision =
	| { kind: "default" }
	| {
			kind: "register";
			registration: DureProviderCredentialProfileRegistrationV1;
	  }
	| { kind: "refuse"; message: string };

const extensionRefusal: AccountDecision = {
	kind: "refuse",
	message: "Account selection is unavailable for this provider.",
};

function unavailable(
	state: AccountSelectionState,
	provider: Provider,
	reason: string,
): AccountDecision {
	const choices = state.accounts
		.filter((account) => account.provider === provider)
		.map(({ id, name }) => (name && name !== id ? `${id} (${name})` : id));
	return {
		kind: "refuse",
		message: `${reason}. Account IDs in this app: ${choices.join(", ") || "none"}.`,
	};
}

/** The page decides even when native code will deliver the answer later.
 * Only the backend receiving the Run can pin a credential generation. */
function decide(
	state: AccountSelectionState,
	provider: Provider | undefined,
	account?: string,
): AccountDecision {
	if (!provider) {
		// Backend extensions can launch without a desktop account model.
		return account === undefined || account === "default"
			? { kind: "default" }
			: extensionRefusal;
	}
	try {
		const selected = resolveAgentLaunchCredential({
			provider,
			accounts: state.accounts,
			activeAccountId: state.activeAccounts[provider],
			requestedAccountId: account === "default" ? null : account,
		});
		if (!selected.account) return { kind: "default" };
		const registration = launchAccountRegistration(selected.account);
		validateCredentialProfileRegistration(registration);
		return { kind: "register", registration };
	} catch (error) {
		if (error instanceof AgentLaunchCredentialUnavailableError)
			return unavailable(state, provider, error.message);
		return {
			kind: "refuse",
			message: error instanceof Error ? error.message : String(error),
		};
	}
}

export function cliRunAccountAnswers(state: AccountSelectionState) {
	function answers(provider?: Provider) {
		const ids = state.accounts
			.filter((a) => a.provider === provider)
			.map((a) => a.id);
		return {
			active: decide(state, provider),
			named: Object.fromEntries(
				["default", ...ids].map((id) => [id, decide(state, provider, id)]),
			),
			missing: provider
				? unavailable(
						state,
						provider,
						`credential reference is unavailable for ${provider}`,
					)
				: extensionRefusal,
		};
	}
	return {
		providers: Object.fromEntries(ACTIVE_PROVIDER_IDS.map((id) => [id, answers(id)])),
		extension: answers(),
	};
}

export async function resolveCliRunAccount(
	params: Record<string, unknown>,
	dependencies = {
		readState: (): AccountSelectionState => useStore.getState(),
		resolveRoute: resolveSelectedDureBackendRouteAuthority,
		register: registerDureProviderCredentialProfile,
	},
) {
	const { providerId, backendProfileId, account } = params;
	if (
		!isDureDomainIdV1(providerId) ||
		!isDureBackendProfileIdV1(backendProfileId) ||
		(account !== undefined && (typeof account !== "string" || !account))
	) {
		throw new Error(
			"A provider, backend profile and optional account ID are required.",
		);
	}
	const provider = ACTIVE_PROVIDER_IDS.find((id) => id === providerId);
	const decision = decide(dependencies.readState(), provider, account);
	if (decision.kind === "refuse") throw new Error(decision.message);
	if (decision.kind === "default")
		return {
			ok: true,
			schemaVersion: 1,
			executionProfile: { kind: "provider_default" },
		};
	const routeAuthority = await dependencies.resolveRoute(backendProfileId);
	const executionProfile = await dependencies.register(decision.registration, {
		profileId: routeAuthority.profileId,
		routeAuthority,
	});
	return { ok: true, schemaVersion: 1, executionProfile };
}
