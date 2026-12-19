import {
	type AgentExecutionProfileV1,
	isAgentCredentialReferenceV1,
} from "@/lib/agents/chat/agentConversationContract";
import { t } from "@/lib/i18n";
import {
	createDureBackendRequester,
	type DureBackendInvoke,
	DureBackendRequestError,
} from "@/lib/ipc/dureBackend";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { isDureDomainIdV1 } from "@/lib/ipc/dureProtocolIdentity";
import { asRecord as record } from "@/lib/payloadGuards";
import type { Provider } from "@/types";

const DIRECTORY_NAME = /^[A-Za-z0-9_-]{1,160}$/;
const SUPPORTED_PROVIDERS = new Set<Provider>(["claude", "codex"]);

export interface DureProviderCredentialProfileRegistrationV1 {
	providerId: Provider;
	referenceId: string;
	profileDirectoryName: string;
}

/** Credential-profile launch coverage of the detached backend. Keep this
 * provider-specific policy at the adapter boundary until a second provider
 * ships the same native fallback contract. */
export function supportsDureProviderCredentialSpawn(
	provider: Provider,
): boolean {
	return SUPPORTED_PROVIDERS.has(provider);
}

function contractError() {
	return new DureBackendRequestError(
		"provider_credential_profile_response_invalid",
		t("ipc.dureRun.invalidResponse"),
		{ kind: "contract" },
	);
}

function createCredentialProfileRequester(options?: {
	profileId?: string;
	invokeCommand?: DureBackendInvoke;
}) {
	return createDureBackendRequester({
		profileId: options?.profileId ?? "local",
		invokeCommand: options?.invokeCommand,
		invalidResponseCode: "provider_credential_profile_response_invalid",
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "provider_credential_profile_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "provider_credential_profile_transport_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});
}

/** Replaces the accounts this computer's backend records as selected in the
 * app of `appChannel`. A provider that is not listed uses its default login. */
export async function publishDureSelectedAccounts(
	selection: {
		appChannel: string;
		accounts: Partial<Record<Provider, string>>;
	},
	invokeCommand?: DureBackendInvoke,
): Promise<void> {
	const response = await createCredentialProfileRequester({ invokeCommand })(
		"provider_credential_profile.select",
		{ schemaVersion: 1, ...selection },
	);
	if (response.result.schemaVersion !== 1) throw contractError();
}

export async function registerDureProviderCredentialProfile(
	request: DureProviderCredentialProfileRegistrationV1,
	options?: {
		profileId?: string;
		routeAuthority?: DureBackendRouteAuthorityV1;
		invokeCommand?: DureBackendInvoke;
	},
): Promise<Extract<AgentExecutionProfileV1, { kind: "credential_reference" }>> {
	if (
		!isAgentCredentialReferenceV1(request.referenceId) ||
		!DIRECTORY_NAME.test(request.profileDirectoryName) ||
		!request.profileDirectoryName.startsWith(`${request.providerId}-`)
	) {
		throw contractError();
	}
	const backendRequest = createCredentialProfileRequester(options);
	const response = await backendRequest(
		"provider_credential_profile.register",
		{
			schemaVersion: 1,
			...request,
		},
		options?.routeAuthority
			? { kind: "exact", authority: options.routeAuthority }
			: undefined,
	);
	const profile = record(response.result.profile);
	if (
		response.result.schemaVersion !== 1 ||
		!profile ||
		profile.schemaVersion !== 1 ||
		profile.providerId !== request.providerId ||
		profile.referenceId !== request.referenceId ||
		!isDureDomainIdV1(profile.credentialGeneration)
	) {
		throw contractError();
	}
	return {
		kind: "credential_reference",
		reference_id: request.referenceId,
		credential_generation: profile.credentialGeneration,
	};
}

/** The capability of a backend that keeps a name for each registered login
 * (#2659). One without it keeps none, and an account's name stays the app's
 * own. */
export const ACCOUNT_NAME_CAPABILITY = "provider_credential_profile.rename.v1";

/** Names the login registered under `referenceId`, any of its IDs, on this
 * computer's backend, for the app, the CLI and the phone. Returns the name
 * the backend keeps. Fails with `provider_credential_profile_name_taken`
 * when another login of the provider has it in any case,
 * `provider_credential_profile_unregistered` when no login has the ID, and
 * with `ACCOUNT_NAME_CAPABILITY` on a backend that keeps no names. */
export async function renameDureProviderCredentialProfile(
	request: { providerId: Provider; referenceId: string; name: string },
	options?: { profileId?: string; invokeCommand?: DureBackendInvoke },
): Promise<string> {
	const response = await createCredentialProfileRequester(options)(
		"provider_credential_profile.rename",
		{ schemaVersion: 1, ...request },
	);
	const name = record(response.result.name)?.name;
	if (response.result.schemaVersion !== 1 || typeof name !== "string" || !name) {
		throw contractError();
	}
	return name;
}

/** Forgets the name of the login registered under `referenceId`, any of its
 * IDs, on this computer's backend, once the app no longer lists the account:
 * the name then selects nothing and another login may take it. The login
 * stays registered. Fails with `provider_credential_profile_unregistered`
 * when no login has the ID, and on a backend that keeps no names. */
export async function clearDureProviderCredentialProfileName(
	request: { providerId: Provider; referenceId: string },
	options?: { profileId?: string; invokeCommand?: DureBackendInvoke },
): Promise<void> {
	const response = await createCredentialProfileRequester(options)(
		"provider_credential_profile.clear_name",
		{ schemaVersion: 1, ...request },
	);
	if (response.result.schemaVersion !== 1) throw contractError();
}
