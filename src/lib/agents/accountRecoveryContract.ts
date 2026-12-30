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

/** Accounts of other providers than `providerId`, which its agents may go on
 * with at a limit (#2857). */
export function parseGoOnAccounts(
	value: unknown,
	providerId: string,
): RecoveryAccount[] | undefined {
	if (!Array.isArray(value)) return;
	const accounts = value.map(parseAccount);
	return accounts.every(
		(account) => account && account.profile.providerId !== providerId,
	)
		? (accounts as RecoveryAccount[])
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

/** A native terminal Agent whose model's quota group ran out (#1925), which
 * nothing continues by itself: the Host's error episode (`terminalEpoch`,
 * `attentionId`) the account's usage reading made a limit, and when the group
 * runs again (Unix ms). The backend lists it until then, or until the
 * episode ends. Shown, never acted on. */
export interface RecoveryLimitReached {
	agentId: string;
	terminalEpoch: string;
	attentionId: string;
	resetsAtMs: number;
}

/** Why recovery keeps an Agent on its own account: a person pinned it
 * there, its registered account is not on the recovery list, a recovery group
 * bounds it or every other allowed account, or every other allowed account
 * belongs to another organization. */
const RECOVERY_HOLDS = [
	"pinned",
	"unlisted",
	"outside_group",
	"other_organization",
	"project_accounts",
] as const;
export type RecoveryHold = (typeof RECOVERY_HOLDS)[number];

/** What another account in an Agent's recovery group needs before automatic
 * recovery can move the Agent to it. */
const GROUP_ACCOUNT_NEEDS = [
	"not_listed",
	"signed_out",
	"full",
	"same_login",
	"available",
] as const;
export type RecoveryGroupAccountNeed = (typeof GROUP_ACCOUNT_NEEDS)[number];

interface RecoveryRefusedTarget {
	readonly account: string;
	readonly reason: string;
}

interface RecoveryGroupAccountStatus {
	readonly accountId: string;
	readonly account: string;
	readonly needs: RecoveryGroupAccountNeed;
}

/** Read-only group boundary explanation returned beside `held` on
 * `agent_recovery.read`: refused targets (`"{C} isn't in a group with {A}."`)
 * and what each account in the Agent's own group needs. */
export interface RecoveryHeldDetail {
	readonly keptFor?: readonly string[];
	readonly account: string;
	readonly refused: readonly RecoveryRefusedTarget[];
	readonly groupAccounts: readonly RecoveryGroupAccountStatus[];
}

/** What holds a terminal Agent's move to another provider (#2857): text its
 * person typed there and has not sent. It says nothing of its account. */
export const HELD_FOR_UNSENT_TEXT = "unsent_text";

/** An Agent that recovery keeps where it is, and why. */
export interface RecoveryHeld {
	agentId: string;
	held: RecoveryHold | typeof HELD_FOR_UNSENT_TEXT;
}

/** What one backend's recovery does for its Agents without a person. */
export interface RecoveryWaits {
	waits: RecoveryWait[];
	signedOutSwitches: SignedOutSwitch[];
	/** Absent or empty from a backend that predates the list. */
	held?: RecoveryHeld[];
	/** Every Agent a person kept on its account, waiting or not. Absent from
	 * a backend that predates the list, which says nothing either way. */
	pinned?: string[];
	/** Every Agent recovery keeps on its account at its next limit: the
	 * pinned ones, and those on an account not on the recovery list. Absent
	 * from a backend that predates it, where only a pin keeps an Agent. */
	kept?: string[];
	/** Every terminal Agent a quota group's limit stopped that nothing
	 * continues by itself, until the group runs again. Absent or empty from
	 * a backend that predates the list. */
	limitsReached?: RecoveryLimitReached[];
	/** Every Chat Agent whose last turn a usage limit stopped, while that
	 * limit holds it (#4588): when it resets, for the phone's rows and this
	 * app's card (#4740). `attentionId` is the failed item. Absent or
	 * empty from a backend that predates the list, and while it lists none. */
	chatLimitsReached?: RecoveryLimitReached[];
	/** The limit episode each waiting terminal Agent stopped at, while its
	 * recovery waits for that limit's reset (#4621). Absent from a backend
	 * that predates the list, and while it lists none. */
	waitedLimits?: RecoveryLimitReached[];
	/** The other provider each waiting Agent goes on with, where that
	 * provider's limit resets before its own (#2857). */
	resumeOn?: RecoveryResumeOn[];
	faults?: RecoveryFault[];
	faultsOver?: RecoveryFaultOver[];
	/** The providers whose agents it continues after a passing fault. */
	faultProviders?: string[];
}

/** The organization a provider reports for a login (Claude's organization,
 * Codex's ChatGPT workspace). */
interface RecoveryOrganization {
	id: string;
	name?: string;
	plan?: string;
}

/** One side of a move: the person's name for the account and its
 * organization, null when the provider does not report one. */
interface RecoveryMoveSide {
	name: string;
	organization: RecoveryOrganization | null;
}

/** One account move recovery made for an Agent. A Chat move names the
 * failed item it answered; a terminal Agent's move has none. */
export interface RecoveryMove {
	attemptId: string;
	failureItemId?: string;
	from: RecoveryMoveSide;
	to: RecoveryMoveSide;
}

/** `agent_recovery.read` beyond its observation: why recovery keeps the Agent
 * on its account, optional group boundary details, and every move it made,
 * oldest first. */
export interface AgentRecoveryRead {
	held: RecoveryHold | null;
	heldDetail?: RecoveryHeldDetail | null;
	moves: RecoveryMove[];
}

/** Whether a person kept the Agent on its account, and since when. */
export interface RecoveryPin {
	agentId: string;
	pinned: boolean;
	pinnedAtMs: number | null;
	/** Whether recovery keeps the Agent on its account at its next limit: its
	 * pin, or an account not on the recovery list that nobody turned recovery
	 * on for. Turning recovery on for it then lets it move. */
	kept: boolean;
}

export function isRecoveryHold(value: unknown): value is RecoveryHold {
	return RECOVERY_HOLDS.some((hold) => hold === value);
}

function isGroupAccountNeed(value: unknown): value is RecoveryGroupAccountNeed {
	return GROUP_ACCOUNT_NEEDS.some((need) => need === value);
}

/** Parses `heldDetail` from `agent_recovery.read`. Absent or malformed values
 * return `null` so older/newer backends never cost the rest of the read. */
export function parseRecoveryHeldDetail(
	value: unknown,
): RecoveryHeldDetail | null {
	const detail = asRecord(value);
	if (!detail || !nonEmptyString(detail.account)) return null;
	const refused: RecoveryRefusedTarget[] = [];
	if (Array.isArray(detail.refused)) {
		for (const item of detail.refused) {
			const entry = asRecord(item);
			if (
				entry &&
				nonEmptyString(entry.account) &&
				nonEmptyString(entry.reason)
			) {
				refused.push({ account: entry.account, reason: entry.reason });
			}
		}
	}
	const groupAccounts: RecoveryGroupAccountStatus[] = [];
	if (Array.isArray(detail.groupAccounts)) {
		for (const item of detail.groupAccounts) {
			const entry = asRecord(item);
			if (
				entry &&
				nonEmptyString(entry.accountId) &&
				nonEmptyString(entry.account) &&
				isGroupAccountNeed(entry.needs)
			) {
				groupAccounts.push({
					accountId: entry.accountId,
					account: entry.account,
					needs: entry.needs,
				});
			}
		}
	}
	if (
		Array.isArray(detail.keptFor) &&
		detail.keptFor.length &&
		detail.keptFor.every(nonEmptyString)
	) {
		return {
			account: detail.account,
			keptFor: detail.keptFor,
			refused,
			groupAccounts,
		};
	}
	if (refused.length === 0 && groupAccounts.length === 0) return null;
	return { account: detail.account, refused, groupAccounts };
}

/** Formats `detail` into one concise explanation naming any refused targets
 * and what each account in the Agent's recovery group needs. */
export function formatRecoveryHeldDetail(
	detail: RecoveryHeldDetail | null | undefined,
	labels: {
		readonly refusedReason?: (target: string, source: string) => string;
		readonly groupAccountsPrefix: (accounts: string) => string;
		readonly needs: Readonly<Record<RecoveryGroupAccountNeed, string>>;
	},
): string | undefined {
	if (!detail) return undefined;
	const parts: string[] = detail.refused.map((entry) =>
		labels.refusedReason
			? labels.refusedReason(entry.account, detail.account)
			: entry.reason,
	);
	if (detail.groupAccounts.length > 0) {
		const formatted = detail.groupAccounts
			.map((entry) => `${entry.account} (${labels.needs[entry.needs]})`)
			.join(", ");
		parts.push(labels.groupAccountsPrefix(formatted));
	}
	return parts.length > 0 ? parts.join(" ") : undefined;
}

/** All account IDs that name the same login as `accountId` (including aliases
 * registered for the same credential generation, or `"default"` when absent). */
function loginGroupIds(
	profiles: readonly RecoveryProfile[] | undefined,
	accountId: string | undefined,
): Set<string> {
	if (!accountId) return new Set(["default"]);
	const ids = new Set<string>([accountId]);
	const matched = profiles?.find((profile) => profile.referenceId === accountId);
	if (matched) {
		for (const profile of profiles ?? []) {
			if (profile.credentialGeneration === matched.credentialGeneration) {
				ids.add(profile.referenceId);
			}
		}
	}
	return ids;
}

function groupNamesAny(group: RecoveryGroup, ids: ReadonlySet<string>): boolean {
	return group.accounts.some((account) => ids.has(account));
}

/** Whether `accountId` (or `"default"` when absent) is named in any recovery
 * group of `groups`. */
export function inRecoveryGroup(
	groups: readonly RecoveryGroup[] | undefined,
	profiles: readonly RecoveryProfile[] | undefined,
	accountId: string | undefined,
): boolean {
	if (!groups || groups.length === 0) return false;
	const ids = loginGroupIds(profiles, accountId);
	return groups.some((group) => groupNamesAny(group, ids));
}

/** Mirrors `ProviderRecoveryPolicyV1::group_allows`: an account named in any
 * recovery group shares agents only with accounts it stands in a group with;
 * two accounts in no group are unrestricted by groups. */
export function recoveryGroupAllows(
	groups: readonly RecoveryGroup[] | undefined,
	profiles: readonly RecoveryProfile[] | undefined,
	sourceId: string | undefined,
	targetId: string,
): boolean {
	if (!groups || groups.length === 0) return true;
	const sourceIds = loginGroupIds(profiles, sourceId);
	const targetIds = loginGroupIds(profiles, targetId);
	const sourceGrouped = groups.some((group) => groupNamesAny(group, sourceIds));
	const targetGrouped = groups.some((group) => groupNamesAny(group, targetIds));
	if (!sourceGrouped && !targetGrouped) return true;
	return groups.some(
		(group) =>
			groupNamesAny(group, sourceIds) && groupNamesAny(group, targetIds),
	);
}

/** A backend's `held` list beside its waits: empty when a backend that
 * predates it omits it, `undefined` when it is not a list. An entry without
 * its shape is left out on its own; fields a newer backend adds are ignored. */
export function parseRecoveryHeld(value: unknown): RecoveryHeld[] | undefined {
	if (value === undefined) return [];
	if (!Array.isArray(value)) return;
	return value.flatMap((entry) => {
		const held = asRecord(entry);
		return held &&
			isDureDomainIdV1(held.agentId) &&
			(held.held === HELD_FOR_UNSENT_TEXT || isRecoveryHold(held.held))
			? [{ agentId: held.agentId, held: held.held }]
			: [];
	});
}

/** A backend's list of Agent IDs (`pinned`, `kept`): `null` when a backend
 * that predates it omits it, `undefined` when it is not a list. An entry that
 * is no Agent ID is left out on its own. */
export function parseRecoveryAgentList(
	value: unknown,
): string[] | null | undefined {
	if (value === undefined) return null;
	if (!Array.isArray(value)) return;
	return value.filter(isDureDomainIdV1);
}

function parseMoveSide(value: unknown): RecoveryMoveSide | undefined {
	const side = asRecord(value);
	if (!side || !nonEmptyString(side.name)) return;
	if (side.organization === null) return { name: side.name, organization: null };
	const organization = asRecord(side.organization);
	if (
		!organization ||
		!nonEmptyString(organization.id) ||
		!optionalNonEmptyString(organization.name) ||
		!optionalNonEmptyString(organization.plan)
	)
		return;
	return {
		name: side.name,
		organization: {
			id: organization.id,
			...(organization.name === undefined
				? {}
				: { name: organization.name as string }),
			...(organization.plan === undefined
				? {}
				: { plan: organization.plan as string }),
		},
	};
}

/** A backend's `moves`: empty when a backend that predates the list omits
 * it, `undefined` when it is not a list. An entry without its shape is left
 * out on its own. */
export function parseRecoveryMoves(value: unknown): RecoveryMove[] | undefined {
	if (value === undefined) return [];
	if (!Array.isArray(value)) return;
	return value.flatMap((entry) => {
		const move = asRecord(entry);
		const from = parseMoveSide(move?.from);
		const to = parseMoveSide(move?.to);
		return move &&
			isDureDomainIdV1(move.attemptId) &&
			(move.failureItemId === undefined ||
				isDureDomainIdV1(move.failureItemId)) &&
			from &&
			to
			? [
					{
						attemptId: move.attemptId,
						...(move.failureItemId === undefined
							? {}
							: { failureItemId: move.failureItemId as string }),
						from,
						to,
					},
				]
			: [];
	});
}

/** A backend's pin for `agentId`, or undefined when it is not one. */
export function parseRecoveryPin(
	value: unknown,
	agentId: string,
): RecoveryPin | undefined {
	const pin = asRecord(value);
	if (
		pin?.schemaVersion !== 1 ||
		pin.agentId !== agentId ||
		typeof pin.pinned !== "boolean" ||
		!(pin.pinned
			? nonNegativeInteger(pin.pinnedAtMs)
			: pin.pinnedAtMs === null) ||
		!(pin.kept === undefined || nonEmptyString(pin.kept))
	)
		return;
	return {
		agentId,
		pinned: pin.pinned,
		pinnedAtMs: pin.pinnedAtMs as number | null,
		// Why it is kept, absent when it may move; a backend that predates the
		// reason keeps only a pinned Agent.
		kept: pin.kept !== undefined || pin.pinned,
	};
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

/** A backend's `limitsReached`: empty when a backend that predates the list
 * omits it, `undefined` when it is not a list. An entry without its shape is
 * left out on its own, and fields a newer backend adds are ignored. */
export function parseRecoveryLimitsReached(
	value: unknown,
): RecoveryLimitReached[] | undefined {
	if (value === undefined) return [];
	if (!Array.isArray(value)) return;
	return value.flatMap((entry) => {
		const limit = asRecord(entry);
		return limit &&
			isDureDomainIdV1(limit.agentId) &&
			nonEmptyString(limit.terminalEpoch) &&
			nonEmptyString(limit.attentionId) &&
			nonNegativeInteger(limit.resetsAtMs)
			? [
					{
						agentId: limit.agentId,
						terminalEpoch: limit.terminalEpoch,
						attentionId: limit.attentionId,
						resetsAtMs: limit.resetsAtMs,
					},
				]
			: [];
	});
}

/** Why a turn was cut off by a fault that passes by itself (#4529). */
export type RecoveryFaultCause = "connection_lost" | "overloaded" | "server_error";

/** The wait of an Agent that goes on by itself after such a fault. */
export interface RecoveryFault {
	readonly agentId: string;
	readonly attemptId: string;
	/** Absent when its backend doesn't know it, as after a restart. */
	readonly cause?: RecoveryFaultCause;
	/** The provider did not answer when the wait was over, so there is no time
	 * to name. */
	readonly unreached?: true;
}

const FAULT_CAUSES: ReadonlySet<unknown> = new Set<RecoveryFaultCause>([
	"connection_lost",
	"overloaded",
	"server_error",
]);

/** A backend's `faults`, read as `parseRecoveryLimitsReached` reads its list.
 * A cause that a newer backend adds reads as not known. */
export function parseRecoveryFaults(value: unknown): RecoveryFault[] | undefined {
	if (value === undefined) return [];
	if (!Array.isArray(value)) return;
	return value.flatMap((entry): RecoveryFault[] => {
		const fault = asRecord(entry);
		if (!fault || !isDureDomainIdV1(fault.agentId) || !nonEmptyString(fault.attemptId)) return [];
		return [
			{
				agentId: fault.agentId,
				attemptId: fault.attemptId,
				...(FAULT_CAUSES.has(fault.cause) ? { cause: fault.cause as RecoveryFaultCause } : {}),
				...(fault.unreached === true ? { unreached: true } : {}),
			},
		];
	});
}

/** How an Agent's error ended for its backend's recovery: the Agent was just
 * told to go on and its turn has yet to start, nothing goes on after it by
 * itself, or the person left the Agent stopped there, so it calls nobody. */
type RecoveryFaultOutcome = "went_on" | "lasts" | "left";

/** An Agent's error its backend's recovery is done with. */
export interface RecoveryFaultOver {
	readonly agentId: string;
	readonly terminalEpoch: string;
	readonly attentionId: string;
	readonly outcome: RecoveryFaultOutcome;
}

const FAULT_OUTCOMES: ReadonlySet<unknown> = new Set<RecoveryFaultOutcome>(["went_on", "lasts", "left"]);

/** A backend's `faultsOver`, read as `parseRecoveryLimitsReached` reads its
 * list. */
export function parseRecoveryFaultsOver(value: unknown): RecoveryFaultOver[] | undefined {
	if (value === undefined) return [];
	if (!Array.isArray(value)) return;
	return value.flatMap((entry): RecoveryFaultOver[] => {
		const over = asRecord(entry);
		if (
			!over ||
			!isDureDomainIdV1(over.agentId) ||
			!nonEmptyString(over.terminalEpoch) ||
			!nonEmptyString(over.attentionId) ||
			!FAULT_OUTCOMES.has(over.outcome)
		)
			return [];
		return [
			{
				agentId: over.agentId,
				terminalEpoch: over.terminalEpoch,
				attentionId: over.attentionId,
				outcome: over.outcome as RecoveryFaultOutcome,
			},
		];
	});
}

function optionalNonEmptyString(value: unknown): boolean {
	return value === undefined || nonEmptyString(value);
}

/** The other provider an Agent goes on with when its wait is over. */
export interface RecoveryResumeOn {
	readonly agentId: string;
	readonly attemptId: string;
	readonly providerId: string;
}

/** A backend's `resumeOn`. It only adds to what a wait says, so an entry
 * this client can't read costs only itself. */
export function parseRecoveryResumeOn(value: unknown): RecoveryResumeOn[] {
	if (!Array.isArray(value)) return [];
	return value.flatMap((entry): RecoveryResumeOn[] => {
		const on = asRecord(entry);
		if (!on || !isDureDomainIdV1(on.agentId) || !nonEmptyString(on.attemptId) || !nonEmptyString(on.providerId)) return [];
		return [{ agentId: on.agentId, attemptId: on.attemptId, providerId: on.providerId }];
	});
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
