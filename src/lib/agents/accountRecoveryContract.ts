import { isDureDomainIdV1 } from "@/lib/ipc/dureProtocolIdentity";
import {
	asRecord,
	hasOnlyKeys,
	nonEmptyString,
	nonNegativeInteger,
} from "@/lib/payloadGuards";

export interface RecoveryProfile {
	schemaVersion: 1;
	providerId: string;
	referenceId: string;
	credentialGeneration: string;
}
export interface RecoveryAccount {
	profile: RecoveryProfile;
	name: string;
}
/** Accounts a person allowed to share agents whatever their organizations,
 * by account ID (`default` is the provider's own login). */
export interface RecoveryGroup {
	name: string;
	accounts: string[];
}
export interface RecoveryPolicy {
	schemaVersion: 1;
	providerId: string;
	revision: number;
	enabled: boolean;
	accounts: RecoveryAccount[];
	/** Continue the same request once when the reported limit resets. */
	continueAfterReset: boolean;
	/** Set with the CLI; the app keeps them when it saves the policy. */
	groups: RecoveryGroup[];
	activatedAtMs: number | null;
	updatedAtMs: number;
}
export interface RecoveryObservation {
	attemptId: string;
	failureItemId: string;
	target: RecoveryAccount | null;
	/** Only while the same account waits for its reported limit reset:
	 * when it continues. */
	resumeAtMs?: number;
	stopped:
		| { kind: "exhausted" | "superseded" }
		| { kind: "failed"; code: string }
		| null;
	turnState: "prepared" | "accepted" | "failed" | "uncertain" | null;
	createdAtMs: number;
}

export function parseRecoveryProfile(
	value: unknown,
): RecoveryProfile | undefined {
	const profile = asRecord(value);
	if (
		!profile ||
		!hasOnlyKeys(profile, [
			"schemaVersion",
			"providerId",
			"referenceId",
			"credentialGeneration",
		]) ||
		profile.schemaVersion !== 1 ||
		typeof profile.providerId !== "string" ||
		!isDureDomainIdV1(profile.referenceId) ||
		!isDureDomainIdV1(profile.credentialGeneration)
	)
		return;
	return {
		schemaVersion: 1,
		providerId: profile.providerId,
		referenceId: profile.referenceId,
		credentialGeneration: profile.credentialGeneration,
	};
}

function parseGroup(value: unknown): RecoveryGroup | undefined {
	const group = asRecord(value);
	return group &&
		hasOnlyKeys(group, ["name", "accounts"]) &&
		nonEmptyString(group.name) &&
		Array.isArray(group.accounts) &&
		group.accounts.every(nonEmptyString)
		? { name: group.name, accounts: [...group.accounts] }
		: undefined;
}

function parseAccount(value: unknown): RecoveryAccount | undefined {
	const account = asRecord(value);
	const profile = parseRecoveryProfile(account?.profile);
	return account &&
		hasOnlyKeys(account, ["profile", "name"]) &&
		profile &&
		typeof account.name === "string"
		? { profile, name: account.name }
		: undefined;
}

export function parseRecoveryPolicy(
	value: unknown,
): RecoveryPolicy | undefined {
	const policy = asRecord(value);
	if (
		!policy ||
		!hasOnlyKeys(policy, [
			"schemaVersion",
			"providerId",
			"revision",
			"enabled",
			"accounts",
			"continueAfterReset",
			"groups",
			"activatedAtMs",
			"updatedAtMs",
		]) ||
		policy.schemaVersion !== 1 ||
		typeof policy.providerId !== "string" ||
		!nonNegativeInteger(policy.revision) ||
		typeof policy.enabled !== "boolean" ||
		// Absent when off, as backends that predate it send the policy.
		![undefined, true, false].includes(
			policy.continueAfterReset as boolean | undefined,
		) ||
		!Array.isArray(policy.accounts) ||
		!(
			policy.activatedAtMs === null || nonNegativeInteger(policy.activatedAtMs)
		) ||
		!nonNegativeInteger(policy.updatedAtMs)
	)
		return;
	const accounts = policy.accounts.map(parseAccount);
	// Absent when none, as backends that predate groups send the policy.
	const groups =
		policy.groups === undefined
			? []
			: Array.isArray(policy.groups)
				? policy.groups.map(parseGroup)
				: [undefined];
	if (
		accounts.some(
			(account) => !account || account.profile.providerId !== policy.providerId,
		) ||
		groups.some((group) => !group)
	)
		return;
	return {
		schemaVersion: 1,
		providerId: policy.providerId,
		revision: policy.revision,
		enabled: policy.enabled,
		accounts: accounts as RecoveryAccount[],
		continueAfterReset: policy.continueAfterReset === true,
		groups: groups as RecoveryGroup[],
		activatedAtMs: policy.activatedAtMs,
		updatedAtMs: policy.updatedAtMs,
	};
}

export function parseRecoveryObservation(
	value: unknown,
): RecoveryObservation | undefined {
	const observation = asRecord(value);
	const target =
		observation?.target === null ? null : parseAccount(observation?.target);
	const stopped = asRecord(observation?.stopped);
	if (
		!observation ||
		!hasOnlyKeys(observation, [
			"attemptId",
			"failureItemId",
			"target",
			"resumeAtMs",
			"stopped",
			"turnState",
			"createdAtMs",
		]) ||
		!isDureDomainIdV1(observation.attemptId) ||
		!isDureDomainIdV1(observation.failureItemId) ||
		target === undefined ||
		// Present only while the same account waits for its reset.
		(observation.resumeAtMs !== undefined &&
			(target !== null || !nonNegativeInteger(observation.resumeAtMs))) ||
		!nonNegativeInteger(observation.createdAtMs) ||
		![null, "prepared", "accepted", "failed", "uncertain"].includes(
			observation.turnState as string | null,
		) ||
		!(
			observation.stopped === null ||
			(stopped &&
				((["exhausted", "superseded"].includes(String(stopped.kind)) &&
					hasOnlyKeys(stopped, ["kind"])) ||
					(stopped.kind === "failed" &&
						typeof stopped.code === "string" &&
						hasOnlyKeys(stopped, ["kind", "code"]))))
		)
	)
		return;
	return {
		attemptId: observation.attemptId,
		failureItemId: observation.failureItemId,
		target,
		...(observation.resumeAtMs !== undefined
			? { resumeAtMs: observation.resumeAtMs as number }
			: {}),
		stopped: observation.stopped as RecoveryObservation["stopped"],
		turnState: observation.turnState as RecoveryObservation["turnState"],
		createdAtMs: observation.createdAtMs,
	};
}

/** An Agent the backend continues on its own once its usage limit resets. */
export interface RecoveryWait {
	agentId: string;
	attemptId: string;
	/** When the same account continues it (Unix ms). */
	resumeAtMs: number;
}

/** A native terminal Agent the backend's recovery moves to another account
 * if its sign-in expires in `terminalEpoch`, the Host generation recovery
 * watches. The listing is a promise until recovery takes the episode:
 * `movingAttentionId` is the sign-in episode there its unfinished attempt is
 * moving, and `stoppedAttentionId` the one its last attempt stopped on
 * without moving it, which waits for a person. */
export interface SignedOutSwitch {
	agentId: string;
	terminalEpoch: string;
	movingAttentionId?: string;
	stoppedAttentionId?: string;
}

/** What one backend's recovery does for its Agents without a person. */
export interface RecoveryWaits {
	waits: RecoveryWait[];
	signedOutSwitches: SignedOutSwitch[];
}

/** A backend's `signedOutSwitches`: empty when a backend that predates the
 * list omits it, `undefined` when it is not a list. An entry without its
 * shape is left out on its own, and fields a newer backend adds are ignored,
 * so one entry never costs the rest of the read: that Agent reads as its
 * Host shows it. */
export function parseSignedOutSwitches(
	value: unknown,
): SignedOutSwitch[] | undefined {
	if (value === undefined) return [];
	if (!Array.isArray(value)) return;
	const switches: SignedOutSwitch[] = [];
	for (const entry of value) {
		const move = asRecord(entry);
		if (
			!move ||
			!isDureDomainIdV1(move.agentId) ||
			!nonEmptyString(move.terminalEpoch) ||
			!optionalNonEmptyString(move.movingAttentionId) ||
			!optionalNonEmptyString(move.stoppedAttentionId)
		)
			continue;
		switches.push({
			agentId: move.agentId,
			terminalEpoch: move.terminalEpoch,
			...(move.movingAttentionId === undefined
				? {}
				: { movingAttentionId: move.movingAttentionId as string }),
			...(move.stoppedAttentionId === undefined
				? {}
				: { stoppedAttentionId: move.stoppedAttentionId as string }),
		});
	}
	return switches;
}

function optionalNonEmptyString(value: unknown): boolean {
	return value === undefined || nonEmptyString(value);
}

/** A backend's `agent_recovery.waits` list, or `undefined` when any entry
 * does not have exactly the wait shape. */
export function parseRecoveryWaits(value: unknown): RecoveryWait[] | undefined {
	if (!Array.isArray(value)) return;
	const waits: RecoveryWait[] = [];
	for (const entry of value) {
		const wait = asRecord(entry);
		if (
			!wait ||
			!hasOnlyKeys(wait, ["agentId", "attemptId", "resumeAtMs"]) ||
			!isDureDomainIdV1(wait.agentId) ||
			!isDureDomainIdV1(wait.attemptId) ||
			!nonNegativeInteger(wait.resumeAtMs)
		)
			return;
		waits.push({
			agentId: wait.agentId,
			attemptId: wait.attemptId,
			resumeAtMs: wait.resumeAtMs,
		});
	}
	return waits;
}
