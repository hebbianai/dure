// ipc/sessions — 터미널 세션(pty/ssh 통합) 수명주기.
//
// ipc.ts 도메인 분할 1단계(2026-08-01): 내용은 구 src/lib/ipc.ts에서 그대로
// 옮겨졌고, 소비자는 barrel(src/lib/ipc.ts)을 통해 기존 경로를 유지한다.
// invoke 래퍼는 이 디렉토리에만 둔다(architecture fitness 게이트가 강제).

import { invoke } from "@tauri-apps/api/core";
import {
	type ShownConversation,
	withReadableTitles,
	withReadableTurns,
} from "@/lib/agents/conversationTitle";
import {
	isManagedCreateChainStopReceiptV2,
	type ManagedCreateReconcileIdentityV1,
} from "@/lib/hmux/managed/managedCreateChainStopReceipt";
import { managedCreateInvokeOutcomeUnknown } from "@/lib/hmux/managed/managedCreateResolution";
import {
	isRemoteHmuxCatalogReceiptV1,
	isRemoteHmuxHostTrustV1,
	isRemoteHmuxManagedRehostReceiptV1,
	isRemoteHmuxManagedStopReceiptV1,
	isRemoteHmuxProvisionReceiptV1,
	isRemoteHmuxStandaloneCreateReceiptV1,
	parseRemoteHmuxManagedCreateAdvanceResolutionV1,
	planRemoteHmuxCatalogTarget,
	type RemoteHmuxCatalogReceiptV1,
	type RemoteHmuxCatalogTargetV1,
	type RemoteHmuxHostTrustV1,
	type RemoteHmuxManagedCreateAdvanceResolutionV1,
	type RemoteHmuxManagedCreateChainStopRequestV2,
	type RemoteHmuxManagedCreateRequestV1,
	type RemoteHmuxManagedRehostReceiptV1,
	type RemoteHmuxManagedRehostReconcileRequestV1,
	type RemoteHmuxManagedRehostRequestV1,
	type RemoteHmuxManagedStopRequestV1,
	type RemoteHmuxProvisionReceiptV1,
	type RemoteHmuxStandaloneCreateReceiptV1,
	type RemoteHmuxStandaloneCreateRequestV1,
} from "@/lib/hmux/remote/remoteHmuxBroker";
import { BACKEND_FEATURES } from "@/lib/platform/backendCompatibility";
import {
	type SshCommandSource,
	sshCommandExecution,
} from "@/lib/ssh/sshCommandExecution";
import { sshConfigRoute } from "@/lib/ssh/sshConfigRegistration";
import { sshHostSecretId } from "@/lib/ssh/sshCredentialClaim";
import type { TrustedSshTargetV1 } from "@/lib/ssh/trustedSshTarget";
import type {
	Provider,
	SshConfigScan,
	SshCredentialClaimV1,
	SshHostConfig,
	TerminalEnvironment,
} from "@/types";
import { backendSupports } from "./core";
import type {
	ExecResult,
	HmuxCommandInputReceipt,
	HmuxInitialAgentPromptReceipt,
	HmuxManagedCreateChainStopReceipt,
	HmuxManagedStopReceipt,
	HmuxPaneDepartureReceipt,
	ProviderPreflight,
} from "./hmux";
import {
	HmuxInputPreDispatchError,
	HmuxInputReceiptError,
	parseHmuxCommandInputReceipt,
	parseHmuxInitialAgentPromptReceipt,
} from "./hmuxInputReceipt";

// The legacy PTY/SSH session daemons are fully retired (2026-08-16). Only
// remote-exec (opts-based), credential overlay, conversation listing, and the
// remote-hmux transport wrappers remain in this module.

export const providerPreflight = (opts: {
	provider: Provider;
	command: string;
	cwd: string;
	terminalEnv?: TerminalEnvironment;
	/** Diagnostics include the version unless an executable-only caller opts out. */
	includeVersion?: boolean;
}) =>
	invoke<ProviderPreflight>("provider_preflight", {
		provider: opts.provider,
		command: opts.command,
		cwd: opts.cwd,
		terminalEnv: opts.terminalEnv ?? null,
		includeVersion: opts.includeVersion ?? true,
	});

export interface SshConnectOpts {
	host: string;
	port?: number;
	user: string;
	auth?: "auto" | "password" | "key";
	secretId?: string;
	/** Legacy localStorage migration fallback. */
	password?: string;
	keyPath?: string;
	hostKeyFingerprints?: readonly string[];
	/** The SSH config alias whose route the connection follows. */
	sshConfigAlias?: string;
	/** The known_hosts name of the machine it led to when the Host was saved. */
	knownHostsName?: string;
	/** How the alias reached that machine then. */
	routeDigest?: string;
	/** 원격 hebbian-session 데몬 경로(있으면 지속). 없으면 생 셸. */
	sessionBin?: string;
	/** 데몬 세션 id */
	sessionId?: string;
	initialCommand?: string;
	cols?: number;
	rows?: number;
}

export function hostToOpts(h: SshHostConfig): SshConnectOpts {
	return {
		host: h.host,
		port: h.port,
		user: h.user,
		auth: h.auth,
		secretId: sshHostSecretId(h),
		password: h.password,
		keyPath: h.keyPath,
		...sshConfigRoute(h),
	};
}

export async function prepareTrustedSshTarget(
	hosts: readonly SshHostConfig[],
	hostId: string,
): Promise<TrustedSshTargetV1> {
	const host = hosts.find((candidate) => candidate.id === hostId);
	if (!host) throw new Error("trusted_ssh_host_not_registered");
	const trust = await remoteHmuxKnownHostTrust(host);
	return planRemoteHmuxCatalogTarget(hosts, host.id, trust);
}

export type { TrustedSshTargetV1 } from "@/lib/ssh/trustedSshTarget";

function withReadableRecord<T extends ShownConversation>(
	record: T | null,
): T | null {
	if (!record) return null;
	return withReadableTurns(withReadableTitles([record]))[0] ?? null;
}

export const listProviderConversationRecords = <T extends ShownConversation>() =>
	invoke<T[]>("list_provider_conversations")
		.then(withReadableTitles<T>)
		.then(withReadableTurns<T>);

export const getProviderConversationRecord = <T extends ShownConversation>(
	provider: string,
	conversationId: string,
) =>
	invoke<T | null>("provider_conversation_record", {
		provider,
		conversationId,
	}).then(withReadableRecord<T>);

export const getProviderConversationDetails = <T>(
	provider: string,
	conversationId: string,
) =>
	invoke<T>("provider_conversation_details", {
		provider,
		conversationId,
	});

export const getRemoteProviderConversationRecord = <
	T extends ShownConversation,
>(
	hostId: string,
	opts: SshConnectOpts,
	provider: string,
	conversationId: string,
) =>
	invoke<T | null>("remote_provider_conversation_record", {
		hostId,
		opts,
		provider,
		conversationId,
	}).then(withReadableRecord<T>);

export const getRemoteProviderConversationDetails = <T>(
	hostId: string,
	opts: SshConnectOpts,
	provider: string,
	conversationId: string,
) =>
	invoke<T>("remote_provider_conversation_details", {
		hostId,
		opts,
		provider,
		conversationId,
	});

export const listRemoteProviderConversationRecords = <T extends ShownConversation>(
	hostId: string,
	opts: SshConnectOpts,
) =>
	invoke<T[]>("list_remote_provider_conversations", { hostId, opts })
		.then(withReadableTitles<T>)
		.then(withReadableTurns<T>);

export const sshSecretSet = (id: string, value: string) =>
	invoke<void>("ssh_secret_set", { id, value });

export const sshSecretCopy = (source: string, destination: string) =>
	invoke<void>("ssh_secret_copy", { source, destination });

export const sshCredentialClaimStage = (
	claims: readonly SshCredentialClaimV1[],
) => invoke<void>("ssh_credential_claim_stage", { claims });

export const sshCredentialClaimActivate = (
	claims: readonly SshCredentialClaimV1[],
) => invoke<void>("ssh_credential_claim_activate", { claims });

export const sshCredentialClaimRetire = (
	claims: readonly SshCredentialClaimV1[],
) => invoke<void>("ssh_credential_claim_retire", { claims });

export const sshCredentialClaimReconcile = (
	liveClaims: readonly SshCredentialClaimV1[],
	referencedIds: readonly string[],
) =>
	invoke<{
		deleted: string[];
		retained: string[];
		failures: Array<{ id: string; error: string }>;
	}>("ssh_credential_claim_reconcile", { liveClaims, referencedIds });

export async function remoteHmuxCatalog(
	target: RemoteHmuxCatalogTargetV1,
	standalone?: RemoteHmuxCatalogReceiptV1["endedStandalone"],
): Promise<RemoteHmuxCatalogReceiptV1> {
	if (!(await backendSupports(BACKEND_FEATURES.hmuxRemoteCatalog))) {
		throw new Error("remote_hmux_catalog_backend_unavailable");
	}
	const { schemaVersion: _schemaVersion, ...request } = target;
	const receipt = await invoke<unknown>("remote_hmux_catalog", {
		request,
		...(standalone ? { standalone } : {}),
	});
	if (!isRemoteHmuxCatalogReceiptV1(receipt, target.hostId)) {
		throw new Error("remote_hmux_catalog_receipt_invalid");
	}
	return receipt;
}

/**
 * 이 상자의 hmux 를 이 앱이 들고 있는 빌드로 맞춘다.
 *
 * 이미 최신이면 바이트를 하나도 안 올리고 `alreadyCurrent` 로 돌아온다. 그것도
 * 성공이고, 화면은 그렇게 그려야 한다.
 */
export async function remoteHmuxProvision(
	target: RemoteHmuxCatalogTargetV1,
): Promise<RemoteHmuxProvisionReceiptV1> {
	if (!(await backendSupports(BACKEND_FEATURES.hmuxRemoteProvision))) {
		throw new Error("remote_hmux_provision_backend_unavailable");
	}
	const { schemaVersion: _schemaVersion, ...request } = target;
	const receipt = await invoke<unknown>("remote_hmux_provision", { request });
	if (!isRemoteHmuxProvisionReceiptV1(receipt, target.hostId)) {
		throw new Error("remote_hmux_provision_receipt_invalid");
	}
	return receipt;
}

export async function remoteHmuxStandaloneCreate(
	input: RemoteHmuxStandaloneCreateRequestV1,
	pendingOwnerId: string,
): Promise<RemoteHmuxStandaloneCreateReceiptV1> {
	if (!(await backendSupports(BACKEND_FEATURES.hmuxRemoteCreate))) {
		throw new Error("remote_hmux_create_backend_unavailable");
	}
	const { schemaVersion: _schemaVersion, ...target } = input.target;
	const receipt = await invoke<unknown>("remote_hmux_standalone_create", {
		request: {
			...input,
			pendingOwnerId,
			target,
		},
	});
	if (
		!isRemoteHmuxStandaloneCreateReceiptV1(receipt, {
			requestId: input.requestId,
			bridgeNonce: input.bridgeNonce,
			targetSessionId: input.targetSessionId,
		})
	) {
		throw new Error("remote_hmux_create_receipt_invalid");
	}
	return receipt;
}

export async function remoteHmuxManagedCreateAdvance(
	input: RemoteHmuxManagedCreateRequestV1,
): Promise<RemoteHmuxManagedCreateAdvanceResolutionV1> {
	if (
		!(await backendSupports(BACKEND_FEATURES.hmuxRemoteManagedCreateAdvanceV1))
	) {
		throw new Error(
			"remote_hmux_managed_create_advance_v1_backend_unavailable",
		);
	}
	const { schemaVersion: _schemaVersion, ...target } = input.target;
	const { initialPrompt, ...baseInput } = input;
	const launchPromptSupported =
		initialPrompt !== undefined &&
		(await backendSupports(BACKEND_FEATURES.hmuxManagedLaunchPromptV1));
	let receipt: unknown;
	try {
		receipt = await invoke<unknown>("remote_hmux_managed_create_advance_v1", {
			request: {
				...baseInput,
				target,
				...(launchPromptSupported ? { initialPrompt } : {}),
			},
		});
	} catch (error) {
		throw managedCreateInvokeOutcomeUnknown(error);
	}
	const resolution = parseRemoteHmuxManagedCreateAdvanceResolutionV1(receipt, {
		idempotencyKey: input.idempotencyKey,
		bridgeNonce: input.bridgeNonce,
		sessionId: input.sessionId,
		workspaceId: input.workspaceId,
		providerId: input.providerId,
	});
	if (!resolution) {
		throw managedCreateInvokeOutcomeUnknown(
			new Error("remote_hmux_managed_create_resolution_invalid"),
		);
	}
	return resolution;
}

export async function remoteHmuxManagedRehost(
	input: RemoteHmuxManagedRehostRequestV1,
): Promise<RemoteHmuxManagedRehostReceiptV1> {
	if (!(await backendSupports(BACKEND_FEATURES.hmuxRemoteManagedRehost))) {
		throw new Error("remote_hmux_managed_rehost_backend_unavailable");
	}
	const { schemaVersion: _schemaVersion, ...target } = input.target;
	const receipt = await invoke<unknown>("remote_hmux_managed_rehost", {
		request: { ...input, target },
	});
	if (
		!isRemoteHmuxManagedRehostReceiptV1(receipt, {
			operationId: input.operationId,
			bridgeNonce: input.bridgeNonce,
			sourceSessionId: input.sourceSessionId,
			sourceWorkspaceId: input.sourceWorkspaceId,
		})
	) {
		throw new Error("remote_hmux_managed_rehost_receipt_invalid");
	}
	return receipt;
}

export async function remoteHmuxManagedRehostReconcile(
	input: RemoteHmuxManagedRehostReconcileRequestV1,
): Promise<RemoteHmuxManagedRehostReceiptV1 | null> {
	if (!(await backendSupports(BACKEND_FEATURES.hmuxRemoteManagedRehost))) {
		throw new Error("remote_hmux_managed_rehost_backend_unavailable");
	}
	const { schemaVersion: _schemaVersion, ...target } = input.target;
	const receipt = await invoke<unknown>(
		"remote_hmux_managed_rehost_reconcile",
		{
			request: {
				target,
				operationId: input.operationId,
				sourceSessionId: input.sourceSessionId,
				sourceWorkspaceId: input.sourceWorkspaceId,
				bridgeNonce: input.bridgeNonce,
			},
		},
	);
	if (receipt === null) return null;
	if (
		!isRemoteHmuxManagedRehostReceiptV1(receipt, {
			operationId: input.operationId,
			bridgeNonce: input.bridgeNonce,
			sourceSessionId: input.sourceSessionId,
			sourceWorkspaceId: input.sourceWorkspaceId,
		})
	) {
		throw new Error("remote_hmux_managed_rehost_receipt_invalid");
	}
	return receipt;
}

export async function remoteHmuxManagedStop(
	input: RemoteHmuxManagedStopRequestV1,
): Promise<HmuxManagedStopReceipt> {
	if (!(await backendSupports(BACKEND_FEATURES.hmuxRemoteManagedStop))) {
		throw new Error("remote_hmux_managed_stop_backend_unavailable");
	}
	const { schemaVersion: _schemaVersion, ...target } = input.target;
	const receipt = await invoke<unknown>("remote_hmux_managed_stop", {
		request: {
			target,
			stopId: input.stopId,
			sessionId: input.sessionId,
			workspaceId: input.workspaceId,
			expectedFence: input.expectedFence,
			...(input.expectedConversation
				? { expectedConversation: input.expectedConversation }
				: {}),
		},
	});
	if (
		!isRemoteHmuxManagedStopReceiptV1(receipt, {
			stopId: input.stopId,
			sessionId: input.sessionId,
			workspaceId: input.workspaceId,
			runnerPrincipal: input.expectedFence.runnerPrincipal,
			runnerInstance: input.expectedFence.runnerInstance,
			channelEpoch: input.expectedFence.channelEpoch,
			hostInstanceId: input.expectedFence.hostInstanceId,
			terminalEpoch: input.expectedFence.terminalEpoch,
		})
	) {
		throw new Error("remote_hmux_managed_stop_receipt_invalid");
	}
	return receipt;
}

export async function remoteHmuxManagedCreateChainStop(
	input: RemoteHmuxManagedCreateChainStopRequestV2,
): Promise<HmuxManagedCreateChainStopReceipt> {
	if (
		!(await backendSupports(
			BACKEND_FEATURES.hmuxRemoteManagedCreateChainStopV2,
		))
	) {
		throw new Error(
			"remote_hmux_managed_create_chain_stop_v2_backend_unavailable",
		);
	}
	const { schemaVersion: _schemaVersion, ...target } = input.target;
	const value = await invoke<unknown>(
		"remote_hmux_managed_create_chain_stop_v2",
		{
			request: {
				target,
				idempotencyKey: input.idempotencyKey,
				sessionId: input.sessionId,
				workspaceId: input.workspaceId,
			},
		},
	);
	if (
		!isManagedCreateChainStopReceiptV2(value, {
			idempotencyKey: input.idempotencyKey,
			sessionId: input.sessionId,
			workspaceId: input.workspaceId,
		})
	) {
		throw new Error("remote_hmux_managed_create_chain_stop_receipt_invalid");
	}
	return value;
}

/** Read the already-closed lifetime and finish only its retained checkout work. */
export async function reconcileManagedCreateChainStop(input: {
	idempotencyKey: string;
	sessionId: string;
	workspaceId: string;
	target?: TrustedSshTargetV1;
}): Promise<HmuxManagedCreateChainStopReceipt | null> {
	const { target: authority, ...identity } = input;
	const request: ManagedCreateReconcileIdentityV1 = {
		schema: "hmux-managed-create-reconcile-v1",
		schemaVersion: 1,
		...identity,
	};
	let target: Omit<TrustedSshTargetV1, "schemaVersion"> | undefined;
	if (authority) {
		const { schemaVersion: _schemaVersion, ...address } = authority;
		target = address;
	}
	const value = await invoke<unknown>(
		"session_checkout_reconcile_managed_close_v1",
		{
			request,
			target: target ?? null,
		},
	);
	if (value === null) return null;
	if (!isManagedCreateChainStopReceiptV2(value, request)) {
		throw new Error("managed_create_chain_stop_reconcile_receipt_invalid");
	}
	return value;
}

export async function remoteHmuxAbandonUnpresented(input: {
	target: RemoteHmuxCatalogTargetV1;
	requestId: string;
	sessionId: string;
	workspaceId: string;
	launchOwnerProof: string;
}): Promise<HmuxPaneDepartureReceipt> {
	const { schemaVersion: _schemaVersion, ...target } = input.target;
	const receipt = await invoke<unknown>(
		"remote_hmux_standalone_abandon_unpresented",
		{
			request: {
				requestId: input.requestId,
				sessionId: input.sessionId,
				workspaceId: input.workspaceId,
				launchOwnerProof: input.launchOwnerProof,
				target,
			},
		},
	);
	return requirePaneDepartureReceipt(receipt);
}

/** The keys a Host's endpoint must offer: those known_hosts holds under the
 *  name OpenSSH looks the Host up by, through its SSH config alias when it
 *  was registered from one. */
export async function remoteHmuxKnownHostTrust(
	host: Pick<
		SshHostConfig,
		| "id"
		| "host"
		| "port"
		| "user"
		| "auth"
		| "sshConfigAlias"
		| "followsSshConfig"
		| "knownHostsName"
		| "routeDigest"
	>,
): Promise<RemoteHmuxHostTrustV1> {
	if (!(await backendSupports(BACKEND_FEATURES.hmuxRemoteKnownHostTrust))) {
		throw new Error("remote_hmux_known_host_trust_backend_unavailable");
	}
	const fingerprints = await invoke<unknown>(
		"remote_hmux_known_host_fingerprints",
		{
			host: host.host,
			port: host.port,
			user: host.user,
			auth: host.auth,
			...sshConfigRoute(host),
		},
	);
	const trust = {
		schemaVersion: 1,
		hostId: host.id,
		hostKeyFingerprints: fingerprints,
	};
	if (
		!Array.isArray(fingerprints) ||
		fingerprints.some((value) => typeof value !== "string") ||
		!isRemoteHmuxHostTrustV1(trust)
	) {
		throw new Error("remote_hmux_known_host_trust_invalid");
	}
	return trust;
}

export async function remoteHmuxCommandInput(input: {
	target: RemoteHmuxCatalogTargetV1;
	session: RemoteHmuxCatalogReceiptV1["sessions"][number];
	text: string;
	submit: boolean;
	draftGuardWaitMs?: number;
	automated?: boolean;
}): Promise<HmuxCommandInputReceipt> {
	if (!(await backendSupports(BACKEND_FEATURES.hmuxRemoteExactInput))) {
		throw new Error("remote_hmux_exact_input_backend_unavailable");
	}
	const { schemaVersion: _schemaVersion, ...target } = input.target;
	const value = await invoke<unknown>("remote_hmux_command_input", {
		request: {
			text: input.text,
			submit: input.submit,
			session: input.session,
			target,
			...(input.draftGuardWaitMs === undefined
				? {}
				: { draftGuardWaitMs: input.draftGuardWaitMs }),
			...(input.automated ? { automated: true } : {}),
		},
	});
	if (!value || typeof value !== "object") {
		throw new HmuxInputReceiptError("remote_hmux_input_receipt_invalid");
	}
	const receipt = value as Record<string, unknown>;
	if (
		receipt.hostId !== input.target.hostId ||
		receipt.sessionId !== input.session.sessionId ||
		receipt.workspaceId !== input.session.workspaceId
	) {
		throw new HmuxInputReceiptError("remote_hmux_input_receipt_invalid");
	}
	return parseHmuxCommandInputReceipt(receipt, {
		terminalEpoch: input.session.terminalEpoch,
		text: input.text.length > 0,
		submit: input.submit,
		draftGuardRequested: input.draftGuardWaitMs !== undefined,
	});
}

export async function remoteHmuxInitialAgentPrompt(input: {
	target: RemoteHmuxCatalogTargetV1;
	session: RemoteHmuxCatalogReceiptV1["sessions"][number];
	prompt: string;
}): Promise<HmuxInitialAgentPromptReceipt> {
	if (!(await backendSupports(BACKEND_FEATURES.hmuxRemoteInitialAgentPrompt))) {
		throw new HmuxInputPreDispatchError(
			"remote_hmux_initial_agent_prompt_backend_unavailable",
		);
	}
	const { schemaVersion: _schemaVersion, ...target } = input.target;
	const value = await invoke<unknown>("remote_hmux_initial_agent_prompt", {
		request: {
			prompt: input.prompt,
			session: input.session,
			target,
		},
	});
	if (!value || typeof value !== "object") {
		throw new HmuxInputReceiptError(
			"remote_hmux_initial_agent_prompt_receipt_invalid",
		);
	}
	const receipt = value as Record<string, unknown>;
	if (
		receipt.hostId !== input.target.hostId ||
		receipt.sessionId !== input.session.sessionId ||
		receipt.workspaceId !== input.session.workspaceId
	) {
		throw new HmuxInputReceiptError(
			"remote_hmux_initial_agent_prompt_receipt_invalid",
		);
	}
	return parseHmuxInitialAgentPromptReceipt(
		receipt,
		input.session.terminalEpoch,
	);
}

function requirePaneDepartureReceipt(value: unknown): HmuxPaneDepartureReceipt {
	if (!value || typeof value !== "object") {
		throw new Error("hmux_pane_departure_receipt_invalid");
	}
	const receipt = value as Partial<HmuxPaneDepartureReceipt>;
	if (
		![
			"policy_updated",
			"retirement_armed",
			"eligible",
			"session_preserved",
			"refused",
		].includes(receipt.state ?? "") ||
		(receipt.reason !== undefined && typeof receipt.reason !== "string") ||
		(receipt.policy !== undefined &&
			(receipt.policy.kind !== "after_graceful_last_client_departure_v1" ||
				!Number.isInteger(receipt.policy.gracePeriodMs) ||
				receipt.policy.gracePeriodMs < 1_000 ||
				receipt.policy.gracePeriodMs > 300_000))
	) {
		throw new Error("hmux_pane_departure_receipt_invalid");
	}
	return receipt as HmuxPaneDepartureReceipt;
}

export async function remoteHmuxDepartGracefully(
	target: RemoteHmuxCatalogTargetV1,
	remoteSession: RemoteHmuxCatalogReceiptV1["sessions"][number],
	ownerId: string,
): Promise<HmuxPaneDepartureReceipt> {
	if (!(await backendSupports(BACKEND_FEATURES.hmuxRemotePaneDeparture))) {
		throw new Error("remote_hmux_pane_departure_backend_unavailable");
	}
	const { schemaVersion: _schemaVersion, ...transportTarget } = target;
	const receipt = await invoke<unknown>("remote_hmux_pane_depart_gracefully", {
		request: {
			ownerId,
			session: remoteSession,
			target: transportTarget,
		},
	});
	return requirePaneDepartureReceipt(receipt);
}

/** A budget an exec may ask for by name; the backend keeps the values
 *  (`ssh::ExecBudgetName`). `git_read` is a diff review read, as large and as
 *  long as one on this computer. */
export type SshExecBudget = "git_read";

export const sshExecOnce = (
	opts: SshConnectOpts,
	source: SshCommandSource,
	budget?: SshExecBudget,
) => {
	const execution = sshCommandExecution(source);
	return invoke<ExecResult>("ssh_exec_once", {
		opts,
		cmd: execution.command,
		...("stdin" in execution ? { stdin: execution.stdin } : {}),
		...(budget === undefined ? {} : { budget }),
	});
};

export interface RemoteAccountOverlayReceipt {
	remoteDirectory: string;
	credentialPresent: boolean;
}

export class SshCredentialOverlayBackendUnavailableError extends Error {
	readonly code = "remote_credential_overlay_backend_unavailable";

	constructor() {
		super("The running backend does not support SSH credential overlays");
		this.name = "SshCredentialOverlayBackendUnavailableError";
	}
}

async function requireSshCredentialOverlayBackend(): Promise<void> {
	if (!(await backendSupports(BACKEND_FEATURES.sshCredentialOverlay))) {
		throw new SshCredentialOverlayBackendUnavailableError();
	}
}

export async function sshPrepareAccountOverlay(
	opts: SshConnectOpts,
	provider: Provider,
	remoteDir: string,
	requireCredential: boolean,
): Promise<RemoteAccountOverlayReceipt> {
	await requireSshCredentialOverlayBackend();
	return invoke<RemoteAccountOverlayReceipt>("ssh_prepare_account_overlay", {
		opts,
		provider,
		remoteDir,
		requireCredential,
	});
}

/** `~/.ssh/config`(+Include)에서 호스트를 읽는다 — 설정 파일별로 묶여서 온다.
 *  읽기 전용이라 실패해도 등록된 호스트 목록에는 영향이 없다. */
export const sshConfigHosts = () => invoke<SshConfigScan>("ssh_config_hosts");

/** The proxy an SSH config alias goes through: its `ProxyJump` hosts, first
 *  to last, or a `ProxyCommand`, whose text stays with `ssh`. */
export type SshAliasProxy =
	| { kind: "jump"; hops: string[] }
	| { kind: "command" };

/** Where a connection to an SSH config alias goes, as `ssh -G` resolves it:
 *  the address, port and account, the proxy it goes through, and why this
 *  platform refuses it, if it does. For the Host `saved`, `accepted` says
 *  whether connections go there, and `lost` tells about an alias the config no
 *  longer defines. */
export const sshConfigAliasRoute = (
	alias: string,
	saved?: Pick<
		SshHostConfig,
		"host" | "port" | "user" | "auth" | "knownHostsName" | "routeDigest"
	>,
) =>
	invoke<{
		host: string;
		port: number;
		user: string;
		knownHostsName: string;
		/** Saved with the Host. It never leaves this computer. */
		routeDigest: string | null;
		/** What differs in how it reaches the saved address and machine, when
		 *  only that does. */
		routeChange: "jump" | "command" | "direct" | "knownHostsFiles" | null;
		accepted: boolean;
		lost: string | null;
		proxy: SshAliasProxy | null;
		refusal: string | null;
	}>("ssh_config_alias_route", {
		alias,
		...(saved && {
			saved: {
				host: saved.host,
				port: saved.port,
				user: saved.user,
				auth: saved.auth,
				knownHostsName: saved.knownHostsName,
				routeDigest: saved.routeDigest,
			},
		}),
	});

/** Why Dure did not log in to a Host, in the parts its English text was made
 *  of. `connect` is a complete command for this computer's shell. */
export type SshHostRefusal = { name: string; jumpHost: boolean } & (
	| {
			reason:
				| "unknown"
				| "certificateAuthority"
				| "knownHostsCommand"
				| "notKept";
			connect: string;
	  }
	| { reason: "revoked" }
	/** The key the server showed is, whatever else is on file. */
	| { reason: "shownRevoked" }
	| { reason: "unreadable"; detail: string }
	| {
			reason: "anotherType";
			/** Such as `ED25519`; null where the type shown is not known. */
			shown: string | null;
			known: string[];
			connect: string;
	  }
	| {
			reason: "changed";
			/** `forget` removes the old key there, and is null for a file the
			 *  computer's administrator keeps, or for Dure's own file of keys a
			 *  person accepted (`keptBy: "dure"`). */
			onFile: {
				file: string;
				lines: number[];
				forget: string | null;
				keptBy?: "dure";
			}[];
			connect: string;
			/** False where ssh would forget a key accepted with `connect`. */
			keepsKeys?: boolean;
	  }
);

/** The refusal whose text is in `text`, or null for one this backend process
 *  did not word. */
export const sshHostRefusal = (text: string) =>
	invoke<SshHostRefusal | null>("ssh_host_refusal", { text });

/** A key OpenSSH accepts for a Host without asking. */
export interface SshTrustedKey {
	/** Such as `ssh-ed25519`. */
	keyType: string;
	/** The key in base64, as known_hosts writes it. */
	blob: string;
	fingerprint: string;
}

/** The keys trusted for a Host where its connections look them up, or why
 *  there are none: `advice` to pass on, `refusal` its parts. */
export type SshTrustedKeys =
	| { state: "trusted"; keys: SshTrustedKey[] }
	| { state: "untrusted"; advice: string; refusal: SshHostRefusal | null };

/** What a question about a Host's key is asked with: where the Host is and how
 *  it is reached, never how it logs in. The app refuses any other field. */
export interface SshHostKeyQuestion {
	host: string;
	port: number;
	user: string;
	auth: "auto" | "password" | "key";
	sshConfigAlias?: string;
	knownHostsName?: string;
	routeDigest?: string;
	/** Written beside a key accepted for the Host. */
	hostId?: string;
}

/** The key a Host's server showed to a handshake that logged in to nothing,
 *  and what it means. `command` shows a person the key to accept; `advice` is
 *  the app's sentence to pass on; `detail` is what a route's proxy printed. */
export type SshKeyCheck =
	| { state: "known"; fingerprint: string; keyType: string }
	| {
			state: "unknown";
			/** Null where a jump host on the way stopped the check. */
			fingerprint: string | null;
			keyType: string | null;
			command: string | null;
			advice: string;
			refusal: SshHostRefusal;
	  }
	| {
			/** A key on file stops it; only whoever runs the server can say what
			 *  to do, so there is no command. */
			state: "changed";
			fingerprint: string;
			keyType: string;
			reason: "changed" | "revoked" | "moved";
			advice: string;
	  }
	/** `unreached` only where no TCP connection to the server stood; without it,
	 *  something else kept the key from being read, or nothing says what. */
	| { state: "unchecked"; advice: string; detail: string | null; unreached?: true };

export const sshHostTrustedKeys = (question: SshHostKeyQuestion) =>
	invoke<SshTrustedKeys>("ssh_host_trusted_keys", { question });

/** Whether a card in the app asks the person about a registered Host's
 *  unknown key, or they declined it, and since when. */
export interface SshKeyAskReceipt {
	state: "waiting" | "declined";
	since: string;
}

/** A check for a registered Host whose key is unknown raises a card. */
export type SshAskedKeyCheck = SshKeyCheck & { ask?: SshKeyAskReceipt };

export const sshHostKeyCheck = (question: SshHostKeyQuestion) =>
	invoke<SshAskedKeyCheck>("ssh_host_key_check", { question });

/** What became of a fingerprint given on the command line. Only `accepted`
 *  stored a key; `advice` is the app's sentence to pass on. */
export interface SshGivenKey {
	fingerprint: string;
	outcome:
		| "accepted"
		| "alreadyTrusted"
		| "mismatch"
		| "shownBefore"
		| "replaced"
		| "notUnknown"
		| "refused";
	advice: string;
	at?: string;
}

/** A key check for a fingerprint given on the command line. */
export type SshGivenKeyCheck = SshAskedKeyCheck & { given: SshGivenKey };

/** The key check, and the key trusted from now on where it matches
 *  `fingerprint` as a first key for its name. */
export const sshHostKeyGiven = (
	question: SshHostKeyQuestion,
	fingerprint: string,
) =>
	invoke<SshGivenKeyCheck>("ssh_host_key_given", { question, fingerprint });

/** A key Dure's own known_hosts trusts for one Host. */
export interface SshAcceptedKey {
	/** The known_hosts name it is filed under. */
	name: string;
	keyType: string;
	fingerprint: string;
	/** How it was accepted: `fingerprint` is one given on the command line. */
	via: string;
	/** When, as `YYYY-MM-DDTHH:MM:SSZ`. */
	at: string;
	hostId: string;
	/** Backend profiles pinned to it, which lose it when it is taken back. */
	pinnedByProfiles: string[];
}

/** Every key accepted in Dure. */
export const sshDureAcceptedKeys = () =>
	invoke<SshAcceptedKey[]>("ssh_dure_accepted_keys");

/** Stops trusting one key accepted in Dure for a Host. */
export const sshHostKeyWithdraw = (hostId: string, fingerprint: string) =>
	invoke<number>("ssh_host_key_withdraw", { hostId, fingerprint });

/** A registered Host's key that waits for the person on a card, or that they
 *  declined. One per known_hosts name. */
export interface SshKeyAsk {
	/** The known_hosts name the key would be filed under. */
	name: string;
	/** The Host that asked last. */
	hostId: string;
	keyType: string;
	fingerprint: string;
	state: "waiting" | "declined";
	/** When the key was read, declined or asked again. */
	since: string;
	/** Keys the server showed before this one, and fingerprints given on the
	 *  command line that it didn't match. */
	earlier: { fingerprint: string; how: "shown" | "given" }[];
	/** Other keys trusted for the name before: accepting this one replaces
	 *  them. */
	replaces: string[];
	/** Keys Dure refused for the name as changed before, this one included
	 *  where it was. */
	changedBefore: string[];
}

/** Every key waiting for the person or declined. */
export const sshHostKeyAsks = () => invoke<SshKeyAsk[]>("ssh_host_key_asks");

/** What became of the person's answer on the card. */
export type SshKeyAskAnswer =
	| { outcome: "accepted"; at: string }
	| { outcome: "declined" | "alreadyTrusted" | "stale" }
	| { outcome: "notUnknown" | "refused"; advice: string };

/** The person's answer on the main window's card about `fingerprint`, the
 *  key of the Host `question` describes. Only the main window may answer. */
export const sshHostKeyAnswer = (
	question: SshHostKeyQuestion & { hostId: string },
	fingerprint: string,
	accept: boolean,
) =>
	invoke<SshKeyAskAnswer>("ssh_host_key_answer", {
		question,
		fingerprint,
		accept,
	});

/** A Host whose key waits on the person, as the main window describes it to
 *  the app for the person's own paired phones: how it is reached, its label
 *  and the Agent that asked. The app builds what a phone shows about the key
 *  from its own files. */
export interface SshKeyAskHost {
	question: SshHostKeyQuestion & { hostId: string };
	label: string;
	askedBy?: string;
}

/** Every Host whose key waits on the person, replacing what the main window
 *  said before. Only the main window may say it. */
export const sshHostKeyAskHosts = (hosts: readonly SshKeyAskHost[]) =>
	invoke<void>("ssh_host_key_ask_hosts", { hosts });

/** Asks again about the key `fingerprint` the person declined under `name`
 *  for a Host: the one its row shows. */
export const sshHostKeyAskAgain = (
	hostId: string,
	name: string,
	fingerprint: string,
) => invoke<boolean>("ssh_host_key_ask_again", { hostId, name, fingerprint });

/** The Host `hostId` is registered, newly or still after a removal that
 *  failed: a key may be accepted for it again. */
export const sshHostRegistered = (hostId: string) =>
	invoke<void>("ssh_host_registered", { hostId });

/** Takes back every key accepted in Dure for a Host that is being `removed`
 *  or dialled at another address. A removed Host stays refused to an accept
 *  still checking its key. */
export const sshHostKeysForget = (hostId: string, removed: boolean) =>
	invoke<number>("ssh_host_keys_forget", { hostId, removed });

/** Copies only the sign-in file of an account here to its folder on the server,
 * and returns the names of the files copied. A sign-in that renews itself is
 * refused (`remote_credential_copy_needs_choice`) unless the person chose to
 * share it. */
export const sshCopyAccount = async (
	opts: SshConnectOpts,
	provider: Provider,
	localDir: string,
	remoteDir: string,
	sharedSignInChosen: boolean,
) => {
	await requireSshCredentialOverlayBackend();
	return invoke<string[]>("ssh_copy_account", {
		opts,
		provider,
		localDir,
		remoteDir,
		sharedSignInChosen,
	});
};
