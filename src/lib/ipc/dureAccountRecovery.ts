import {
	isAccountFolderEntryName,
	OWN_ENTRY_CHECKS,
} from "../../../cli/lib/contracts/account-preparation-check.mjs";
import {
	type AgentRecoveryRead,
	isRecoveryHold,
	parseGoOnAccounts,
	parseRecoveryFaults,
	parseRecoveryFaultsOver,
	parseRecoveryHeld,
	parseRecoveryHeldDetail,
	parseRecoveryLimitsReached,
	parseRecoveryMoves,
	parseRecoveryPin,
	parseRecoveryAgentList,
	parseRecoveryPolicy,
	parseRecoveryResumeOn,
	parseRecoveryProfile,
	parseRecoveryWaits,
	parseSignedOutSwitches,
	type RecoveryAccount,
	type RecoveryFault,
	type RecoveryGroup,
	type RecoveryPin,
	type RecoveryPolicy,
	type RecoveryProfile,
	type RecoveryWaits,
} from "@/lib/agents/accountRecoveryContract";
import { t } from "@/lib/i18n";
import {
	createDureBackendRequester,
	type DureBackendInvoke,
	DureBackendRequestError,
	dureBackendCapabilityMissing,
} from "@/lib/ipc/dureBackend";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { displayName, type LimitNotice, validLimit } from "@/lib/ipc/dureAgentNotices";
import { asRecord, nonEmptyString, nonNegativeInteger } from "@/lib/payloadGuards";
import {
	type RegisteredLoginReading,
	registeredLoginReadings,
} from "@/lib/usage/registeredLoginUsage";

/** The backend capability that keeps an Agent on its account. A backend
 * without it neither pins nor serves why it holds an Agent. */
export const RECOVERY_BOUNDARY_CAPABILITY = "account_recovery.boundary.v1";

/** The backend capability that observes every registered login on its host
 * when asked. A backend without it refuses the request field. */
const LOGIN_OBSERVATION_CAPABILITY = "account_recovery.login_observation.v1";

/** The backend capability that names the other provider a wait ends at when
 * asked (#2857). A backend without it refuses the request field. */
const RESUME_ON_CAPABILITY = "account_recovery.waits.resume_on.v1";

/** An account whose folder has conversations of its own, and where those stay
 * once a switch makes it share the person's. */
export interface OwnConversations {
	readonly profile: RecoveryProfile;
	readonly keptFolder: string;
	/** Files that will be in that folder only. */
	readonly staysBehind: number;
}

function ownConversations(
	value: unknown,
	providerId: string,
): OwnConversations[] | undefined {
	if (!Array.isArray(value)) return;
	const own: OwnConversations[] = [];
	for (const entry of value) {
		const { keptFolder, staysBehind = 0, ...rest } = asRecord(entry) ?? {};
		const profile = parseRecoveryProfile(rest);
		if (
			profile?.providerId !== providerId ||
			typeof keptFolder !== "string" ||
			!keptFolder ||
			!Number.isSafeInteger(staysBehind) ||
			(staysBehind as number) < 0
		)
			return;
		own.push({ profile, keptFolder, staysBehind: staysBehind as number });
	}
	return own;
}

/** An account whose folder has conflicting own entries where Dure links
 * shared provider state (`blockedProfiles` in `provider_recovery.get`, #3530). */
export interface BlockedProfile {
	readonly profile: RecoveryProfile;
	readonly check:
		| "credential_overlay_wrong_type"
		| "credential_overlay_wrong_target";
	readonly entries: readonly string[];
	readonly more: number;
}

const BLOCKED_PROFILE_CHECKS: ReadonlySet<string> = new Set(OWN_ENTRY_CHECKS);

function blockedProfiles(
	value: unknown,
	providerId: string,
): BlockedProfile[] | undefined {
	if (!Array.isArray(value)) return;
	const blocked: BlockedProfile[] = [];
	for (const entry of value) {
		const { check, entries, more = 0, ...rest } = asRecord(entry) ?? {};
		const profile = parseRecoveryProfile(rest);
		if (
			profile?.providerId !== providerId ||
			typeof check !== "string" ||
			!BLOCKED_PROFILE_CHECKS.has(check) ||
			!Array.isArray(entries) ||
			entries.length === 0 ||
			!entries.every(isAccountFolderEntryName) ||
			!Number.isSafeInteger(more) ||
			(more as number) < 0
		)
			return;
		blocked.push({
			profile,
			check: check as BlockedProfile["check"],
			entries: entries as string[],
			more: more as number,
		});
	}
	return blocked;
}

export interface RecoverySettingsSnapshot {
	providerId: string;
	policy: RecoveryPolicy | null;
	profiles: RecoveryProfile[];
	/** The registered logins Dure ran an Agent on; null from a backend that
	 * predates the list, which says nothing either way. */
	agentRan: RecoveryProfile[] | null;
	/** The registered accounts that keep conversations of their own still;
	 * null from a backend that predates sharing them. */
	ownConversations: OwnConversations[] | null;
	/** Registered accounts whose folder holds conflicting own entries where
	 * Dure links shared provider state; null from a backend that predates the
	 * list (#3530). */
	blockedProfiles?: BlockedProfile[] | null;
	/** What the backend observed of each login on its host, by credential
	 * generation; null unless asked for and served. */
	logins: ReadonlyMap<string, RegisteredLoginReading> | null;
	/** The default login has no credential generation. */
	defaultFirstSetupOpen?: boolean;
	/** Exact provider account + org identity pair for the default login, when
	 * observed (#4643). */
	defaultProviderIdentity?: string;
	/** What people call each login, by credential generation (#2659); null
	 * from a backend that keeps no names. The backend owns them: the app, the
	 * CLI and the phone show these. */
	names?: ReadonlyMap<string, string> | null;
	/** Accounts of other providers its Chat agents go on with by themselves
	 * at a limit (#2857); null from a backend that can't. */
	goOnWith?: RecoveryAccount[] | null;
	/** The same for its terminal agents, allowed apart from the Chats. */
	terminalsGoOnWith?: RecoveryAccount[] | null;
	routeAuthority: DureBackendRouteAuthorityV1;
}

/** The names a backend keeps, by credential generation: null when it keeps
 * none, undefined when the list is malformed. */
function loginNames(
	value: unknown,
): ReadonlyMap<string, string> | null | undefined {
	if (value === undefined) return null;
	if (!Array.isArray(value)) return;
	const names = new Map<string, string>();
	for (const entry of value) {
		const named = asRecord(entry);
		const generation = named?.credentialGeneration;
		const name = named?.name;
		if (typeof generation !== "string" || typeof name !== "string" || !name)
			return;
		names.set(generation, name);
	}
	return names;
}

/** A list of one provider's profiles, or undefined when any entry is not. */
function providerProfiles(
	value: unknown,
	providerId: string,
): RecoveryProfile[] | undefined {
	if (!Array.isArray(value)) return;
	const profiles = value.map(parseRecoveryProfile);
	return profiles.every((profile) => profile?.providerId === providerId)
		? (profiles as RecoveryProfile[])
		: undefined;
}

function offerId(id: unknown): id is string {
	return typeof id === "string" && /^[a-f0-9]{32}$/.test(id);
}

export interface LimitMove {
	readonly profileId: string;
	readonly authority: DureBackendRouteAuthorityV1;
	readonly id: string;
	readonly target: string;
	readonly name?: string;
	readonly limit: LimitNotice;
}

export interface LimitMoveOutcome {
	moved: number;
	skipped: number;
	reason: "busy" | "changed" | "failed" | null;
	retryOfferId?: string;
}

export interface RecoverySnapshot extends RecoveryWaits {
	readonly limitMoves?: readonly LimitMove[];
}

export function createAccountRecoveryClient(
	profileId: string,
	invokeCommand?: DureBackendInvoke,
) {
	const request = createDureBackendRequester({
		profileId,
		invokeCommand,
		invalidResponseCode: "provider_recovery_response_invalid",
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "provider_recovery_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "provider_recovery_transport_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});
	function invalid(): never {
		throw new DureBackendRequestError(
			"provider_recovery_response_invalid",
			t("ipc.dureRun.invalidResponse"),
			{ kind: "contract" },
		);
	}
	const readWaits = (resumeOn = false) =>
		request(
			"agent_recovery.waits",
			{ schemaVersion: 1, ...(resumeOn ? { resumeOn } : {}) },
			{ kind: "complete_selected_snapshot" },
		);
	return {
		/** Ask only the generation that said it delivers limit notices.
		 * Older backends reject extra fields on the waits request. */
		async ownsLimit(agentId: string, eventId: string): Promise<boolean> {
			const snapshot = await readWaits();
			if (snapshot.result.limitNotices !== true) return false;
			const response = await request(
				"agent_recovery.waits",
				{ schemaVersion: 1, limitEpisode: { agentId, eventId } },
				{ kind: "exact", authority: snapshot.routeAuthority },
			);
			return response.result.limit === true;
		},
		/** The provider's registered logins and recovery policy. With
		 * `observeLogins` the backend also observes each login on its host,
		 * which asks the provider about every one, so only a caller that
		 * shows the readings asks; a backend that predates them answers
		 * without. */
		async get(
			providerId: string,
			routeAuthority?: DureBackendRouteAuthorityV1,
			{ observeLogins = false }: { observeLogins?: boolean } = {},
		): Promise<RecoverySettingsSnapshot> {
			const route = routeAuthority
				? ({ kind: "exact", authority: routeAuthority } as const)
				: ({ kind: "complete_selected_snapshot" } as const);
			const read = (observe: boolean) =>
				request(
					"provider_recovery.get",
					{ schemaVersion: 1, providerId, ...(observe ? { observeLogins } : {}) },
					route,
				);
			const response = await read(observeLogins).catch((error: unknown) => {
				if (
					observeLogins &&
					dureBackendCapabilityMissing(error, LOGIN_OBSERVATION_CAPABILITY)
				)
					return read(false);
				throw error;
			});
			const policy =
				response.result.policy === null
					? null
					: parseRecoveryPolicy(response.result.policy);
			const profiles = providerProfiles(response.result.profiles, providerId);
			const agentRan =
				response.result.agentRan === undefined
					? null
					: providerProfiles(response.result.agentRan, providerId);
			const own =
				response.result.ownConversations === undefined
					? null
					: ownConversations(response.result.ownConversations, providerId);
			const blocked =
				response.result.blockedProfiles === undefined
					? null
					: blockedProfiles(response.result.blockedProfiles, providerId);
			const names = loginNames(response.result.names);
			const goOn = (accounts: unknown) =>
				accounts === undefined ? null : parseGoOnAccounts(accounts, providerId);
			const goOnWith = goOn(response.result.goOnWith);
			const terminalsGoOnWith = goOn(response.result.terminalsGoOnWith);
			if (
				policy === undefined ||
				(policy && policy.providerId !== providerId) ||
				!profiles ||
				agentRan === undefined ||
				own === undefined ||
				blocked === undefined ||
				names === undefined ||
				goOnWith === undefined ||
				terminalsGoOnWith === undefined
			)
				invalid();
			return {
				providerId,
				policy,
				profiles,
				agentRan,
				ownConversations: own,
				blockedProfiles: blocked,
				logins: registeredLoginReadings(response.result),
				...(typeof response.result.defaultFirstSetupOpen === "boolean"
					? { defaultFirstSetupOpen: response.result.defaultFirstSetupOpen }
					: {}),
				...(typeof response.result.defaultProviderIdentity === "string" &&
				response.result.defaultProviderIdentity
					? {
							defaultProviderIdentity: response.result.defaultProviderIdentity,
						}
					: {}),
				names,
				goOnWith,
				terminalsGoOnWith,
				routeAuthority: response.routeAuthority,
			};
		},
		async put(
			body: {
				providerId: string;
				expectedRevision: number;
				idempotencyKey: string;
				enabled: boolean;
				accounts: RecoveryAccount[];
				continueAfterReset?: boolean;
				/** The policy's groups as read, so saving keeps them. */
				groups?: RecoveryGroup[];
				/** Only to change them: absent, the backend keeps them. */
				goOnWith?: RecoveryAccount[];
				terminalsGoOnWith?: RecoveryAccount[];
			},
			routeAuthority: DureBackendRouteAuthorityV1,
		): Promise<RecoveryPolicy> {
			const { continueAfterReset, groups, goOnWith, terminalsGoOnWith, ...policyBody } = body;
			const response = await request(
				"provider_recovery.put",
				{
					schemaVersion: 1,
					...policyBody,
					// Each sent only when used: a backend that predates it then
					// keeps accepting the policy, and turning it off is omission.
					...(continueAfterReset ? { continueAfterReset } : {}),
					...(groups?.length ? { groups } : {}),
					...(goOnWith ? { goOnWith } : {}),
					...(terminalsGoOnWith ? { terminalsGoOnWith } : {}),
				},
				{ kind: "exact", authority: routeAuthority },
			);
			const policy = parseRecoveryPolicy(response.result.policy);
			if (
				!policy ||
				policy.providerId !== body.providerId ||
				policy.revision !== body.expectedRevision + 1
			)
				invalid();
			return policy;
		},
		/** Every Agent this backend continues on its own once its usage limit
		 * resets, every terminal Agent whose expired sign-in it moves to
		 * another account, and every terminal Agent a quota group's limit
		 * stopped that nothing continues by itself. A backend without the
		 * list fails with its capability. */
		async waits(): Promise<RecoverySnapshot> {
			const response = await readWaits(true).catch((error: unknown) => {
				if (dureBackendCapabilityMissing(error, RESUME_ON_CAPABILITY)) return readWaits();
				throw error;
			});
			const resumeOn = parseRecoveryResumeOn(response.result.resumeOn);
			const waits = parseRecoveryWaits(response.result.waits);
			const signedOutSwitches = parseSignedOutSwitches(
				response.result.signedOutSwitches,
			);
			const held = parseRecoveryHeld(response.result.held);
			const pinned = parseRecoveryAgentList(response.result.pinned);
			const kept = parseRecoveryAgentList(response.result.kept);
			const limitsReached = parseRecoveryLimitsReached(
				response.result.limitsReached,
			);
			const faults = parseRecoveryFaults(response.result.faults);
			const faultsOver = parseRecoveryFaultsOver(response.result.faultsOver);
			const { faultProviders } = response.result;
			if (
				!waits ||
				!signedOutSwitches ||
				!held ||
				pinned === undefined ||
				kept === undefined ||
				!limitsReached ||
				!faults ||
				!faultsOver
			)
				invalid();
			// They only add to what a card says, so an odd list costs nothing else.
			const shownLimits = (value: unknown) =>
				(parseRecoveryLimitsReached(value) ?? []).filter(({ resetsAtMs }) => resetsAtMs > 0);
			const chatLimitsReached = shownLimits(response.result.chatLimitsReached);
			const waitedLimits = shownLimits(response.result.waitedLimits);
			const offers = response.result.limitMoves;
			const limitMoves = Array.isArray(offers) ? offers.flatMap((raw): LimitMove[] => {
				const { id, target, name, limit } = asRecord(raw) ?? {};
				if (!offerId(id) ||
					!displayName(target) || !validLimit(limit, { name }) ||
					!limit.resetsAtMs || limit.resetsAtMs <= Date.now()) return [];
				return [{ profileId, authority: response.routeAuthority, id, target, limit,
					...(displayName(name) ? { name } : {}) }];
			}) : [];
			return {
				...(limitMoves.length ? { limitMoves } : {}),
				waits,
				signedOutSwitches,
				held,
				...(pinned ? { pinned } : {}),
				...(kept ? { kept } : {}),
				...(limitsReached.length ? { limitsReached } : {}),
				...(chatLimitsReached.length ? { chatLimitsReached } : {}),
				...(waitedLimits.length ? { waitedLimits } : {}),
				...(resumeOn.length ? { resumeOn } : {}),
				...(faults.length ? { faults } : {}),
				...(faultsOver.length ? { faultsOver } : {}),
				...(Array.isArray(faultProviders) ? { faultProviders: faultProviders.filter(nonEmptyString) } : {}),
			};
		},
		/** What the person chose for an Agent that waits after a passing fault:
		 * it goes on now, or stays stopped. False when it no longer waits. */
		async settleFault({ agentId, attemptId }: Pick<RecoveryFault, "agentId" | "attemptId">, goOn: boolean): Promise<boolean> {
			const { result } = await request(
				"agent_recovery.fault.settle",
				{ schemaVersion: 1, agentId, attemptId, goOn },
				{ kind: "complete_selected_snapshot" },
			);
			return typeof result.settled === "boolean" ? result.settled : invalid();
		},
		async move(offer: LimitMove): Promise<LimitMoveOutcome> {
			const { result } = await request("agent_runtime.transition",
				{ schemaVersion: 1, limitMove: offer.id },
				{ kind: "exact", authority: offer.authority });
			const { moved, skipped, reason, retryOfferId } = result;
			if (!nonNegativeInteger(moved) || !nonNegativeInteger(skipped) ||
				moved + skipped !== offer.limit.count ||
				(reason !== null && reason !== "failed" && reason !== "busy" && reason !== "changed") ||
				(skipped === 0) !== (reason === null)) invalid();
			return { moved, skipped, reason,
				...(skipped && moved && offerId(retryOfferId) && retryOfferId !== offer.id ? { retryOfferId } : {}),
			} as const;
		},
		/** Why recovery keeps one Agent on its account, and every account
		 * move it made for the Agent, oldest first. */
		async read(agentId: string): Promise<AgentRecoveryRead> {
			const response = await request(
				"agent_recovery.read",
				{ schemaVersion: 1, agentId },
				{ kind: "complete_selected_snapshot" },
			);
			const { held, heldDetail } = response.result;
			const moves = parseRecoveryMoves(response.result.moves);
			if (!moves) invalid();
			// A reason a newer backend adds reads as a plain wait, as in the
			// waits list, so it never costs the moves beside it.
			const detail = parseRecoveryHeldDetail(heldDetail);
			return {
				held: isRecoveryHold(held) ? held : null,
				...(detail ? { heldDetail: detail } : {}),
				moves,
			};
		},
		/** The account a move of the Agent at its limit takes first, by the
		 * order every automatic choice has. Null where the backend may not
		 * choose; a backend that predates it fails with its capability. */
		async suggestion(agentId: string): Promise<RecoveryProfile | null> {
			const { result } = await request(
				"agent_recovery.read",
				{ schemaVersion: 1, agentId, suggest: true },
				{ kind: "complete_selected_snapshot" },
			);
			return result.suggestion === null
				? null
				: (parseRecoveryProfile(result.suggestion) ?? invalid());
		},
		/** Whether a person kept the Agent on its account. A backend without
		 * pins fails with `RECOVERY_BOUNDARY_CAPABILITY`. */
		async pin(
			agentId: string,
		): Promise<{ pin: RecoveryPin; routeAuthority: DureBackendRouteAuthorityV1 }> {
			const response = await request(
				"agent_recovery.pin.get",
				{ schemaVersion: 1, agentId },
				{ kind: "complete_selected_snapshot" },
			);
			const pin = parseRecoveryPin(response.result, agentId);
			return pin
				? { pin, routeAuthority: response.routeAuthority }
				: invalid();
		},
		/** Keeps the Agent on its account, or lets recovery move it again, on
		 * the backend generation that served its pin. */
		async setPin(
			agentId: string,
			pinned: boolean,
			routeAuthority: DureBackendRouteAuthorityV1,
		): Promise<RecoveryPin> {
			const response = await request(
				"agent_recovery.pin.put",
				{ schemaVersion: 1, agentId, pinned },
				{ kind: "exact", authority: routeAuthority },
			);
			const pin = parseRecoveryPin(response.result, agentId);
			return pin && pin.pinned === pinned ? pin : invalid();
		},
	};
}
