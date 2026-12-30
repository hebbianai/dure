/**
 * Answering a phone that asked about, or asked to change, one session's
 * provider account (#287).
 *
 * # One transition
 *
 * A switch runs `requestAgentCredentialTransition`, the transition the
 * desktop account selector runs: the same conversation, and — when a turn is
 * running — a queued switch that happens once the turn ends, never an
 * interruption. The phone gets no second path, so whatever that transition
 * preserves (and whatever later fixes make it preserve, such as launch
 * settings), a switch from the phone preserves too.
 *
 * # The way back
 *
 * A press that names the account the session runs on takes back a switch
 * that waits for the agent's rest (#3902), through the removal the desktop's
 * own Cancel runs. A phone that predates it never sends that press: its sheet
 * does not offer the account in use.
 *
 * The phone sends that press confirmed, as it sends every press, and asks
 * its person nothing first. It restarts nothing only because a switch always
 * gives the agent a new session: a Cancel that arrives after the switch was
 * made names a session that is gone and is answered `session_missing`. A
 * switch that kept its session ID would turn that late Cancel into a switch
 * back that nobody confirmed, so that may not change without a look here.
 *
 * # Why the press has a name
 *
 * A phone whose answer never arrived cannot tell "it did not switch" from
 * "I did not hear". It retries with the same `action_id`, and this answerer
 * hands that retry the switch already running (or already finished) instead
 * of starting another restart.
 *
 * # Why it stops waiting
 *
 * A restart can outlast the hub's round-trip deadline. The answerer stops
 * watching inside the deadline the question carries and says `in_progress`,
 * so the phone tells the person the switch is still running rather than
 * inviting a second press.
 *
 * # Whether an Agent ran, and a remote backend's logins, from the session's
 * # own backend
 *
 * A switch registers the account it moves to on the backend that hosts the
 * session (`agentRuntimeTransitionBackendProfileId`), so that backend is the
 * one asked. A session no backend hosts is not asked about, and this
 * computer's backend never stands in for another's. On a remote backend the
 * same read is the pool: the logins it registered on its host and what it
 * observed of each (#1432). The read stops at the same deadline: a backend
 * still starting or recovering leaves the marks out rather than costing the
 * phone its answer. A remote backend that does not answer leaves no list to
 * say which login the session is on, so the phone is told it could not be
 * read.
 */

import {
	agentLoginBackendProfileId,
	appAccountChoices,
	registryLoginChoices,
	signedInOnlyRegistry,
} from "@/lib/agents/agentAccountChoices";
import type { AgentCredentialTransitionResult } from "@/lib/agents/agentCredentialTransition";
import {
	isSharingNotAgreed,
	isSwitchNotFailed,
	isSwitchRecovering,
} from "@/lib/agents/accountSwitchFailure";
import { agentRuntimeTransitionBackendProfileId } from "@/lib/agents/agentRuntimeProfileSwitch";
import { credentialSwitchFailureDescription } from "@/lib/agents/credentialSwitchFailureDescription";
import {
	projectAccountsSetTag,
	sessionAccountChoices,
	sessionAccountSwitchable,
	sessionAccountUsageObservable,
} from "@/lib/hub/sessionAccount";
import { answerBy } from "@/lib/hub/roundTripDispatch";
import type {
	HubSessionAccountDispatch,
	HubSessionAccountReply,
	SessionAccountChoiceReply,
} from "@/lib/hub/sessionAccountWire";
import { t } from "@/lib/i18n";
import type { UsageRecentReport } from "@/lib/ipc";
import type { RecoverySettingsSnapshot } from "@/lib/ipc/dureAccountRecovery";
import { DureAgentRuntimeSourceActiveError } from "@/lib/ipc/dureAgentRuntime";
import {
	isProjectAccountsNotAllowed,
	isProjectAccountsUnreadable,
	type ManualMovePermitTargetV1,
	PROVIDER_DEFAULT_ACCOUNT_ID,
	type ProjectAccountsGetResultV1,
	type ProjectAccountsManualMoveOverrideV1,
	keptForProjects,
	projectAccountsGoesByOtherApp,
} from "@/lib/ipc/dureProjectAccounts";
import type { AccountChoices } from "@/lib/agents/registeredLoginAccounts";
import type { AccountProfile, Agent, Project, Provider } from "@/types";

export interface SessionAccountPorts {
	/** The agent whose hmux session the phone named, by the catalog's id. */
	readonly agentForSession: (sessionId: string) => Agent | undefined;
	/** The same agent after a transition, which may have replaced its session. */
	readonly agentById: (agentId: string) => Agent | undefined;
	readonly accounts: () => readonly AccountProfile[];
	/** The projects whose hosts name the backend a session runs on. */
	readonly projects: () => readonly Project[];
	/** The shared usage snapshot the selector reads for a provider's
	 * accounts. Usage is advisory: a rejection only leaves the readings out. */
	readonly usage: (provider: Provider) => Promise<UsageRecentReport>;
	/** One backend's registry for a provider (`provider_recovery.get`): the
	 * logins registered there, those it ran an Agent on (null from a backend
	 * that predates the list), what it calls each and, when `observeLogins`,
	 * what it observed of each on its host. Advisory like usage. */
	readonly registry: (
		backendProfileId: string,
		provider: Provider,
		observeLogins: boolean,
	) => Promise<
		Pick<
			RecoverySettingsSnapshot,
			| "profiles"
			| "policy"
			| "agentRan"
			| "logins"
			| "names"
			| "defaultProviderIdentity"
		>
	>;
	/** Per-project allowed account set on the hosting backend, when supported.
	 * Advisory on list reads; verified fresh before any confirmed phone
	 * outside-project switch (#4643 Step B). */
	readonly projectAccounts?: (
		backendProfileId: string,
		projectId: string,
	) => Promise<ProjectAccountsGetResultV1 | null>;
	/** Authorizes one exact account switch outside a project's allowed accounts
	 * from the main window (local one-time permit or remote app-key signature,
	 * never replacing another computer's key) and runs `run(override)`. */
	readonly authorizeManualMove?: <T>(
		backendProfileId: string,
		agentId: string,
		target: Extract<ManualMovePermitTargetV1, { kind: "account" }>,
		run: (override: ProjectAccountsManualMoveOverrideV1) => Promise<T>,
	) => Promise<T>;
	/** The selector's transition. */
	readonly switchAccount: (
		agentId: string,
		targetCredentialId: string | null,
		projectAccountsOverride?: ProjectAccountsManualMoveOverrideV1,
	) => Promise<AgentCredentialTransitionResult>;
	/** Takes the account switch that waits for the agent's rest out of what
	 * waits, and leaves the rest waiting. */
	readonly keepAccount: (agentId: string) => Promise<unknown>;
	/** Whether this window is making or changing a switch for the agent right
	 * now. One that is past its stop lands whatever is taken back meanwhile. */
	readonly switching: (agentId: string) => boolean;
	readonly report: (
		requestId: string,
		reply: HubSessionAccountReply,
	) => Promise<unknown>;
	readonly now?: () => number;
}

/** Finished presses kept for retries after a lost answer. Bounded: a press
 * older than the last few is not one a phone is still retrying. */
const REMEMBERED_PRESSES = 32;

type Settled =
	| { readonly kind: "switched" | "scheduled" }
	| {
			readonly kind: "refused";
			readonly detail: string;
			readonly code: string;
	  }
	/** A switch the backend admitted that waits on a check of the new
	 * account's folder, and finishes by itself once it passes (#2662). */
	| { readonly kind: "under_way"; readonly detail: string };

/** One press being (or already) carried out. */
interface Press {
	readonly agentId: string;
	readonly settled: Promise<Settled>;
}

function refused(detail: string, code: string): HubSessionAccountReply {
	return { outcome: "refused", accounts: [], detail, code };
}

/** A switch under way is still running on this computer, as one that
 * outlasts the hub's deadline is: the phone keeps its press and doesn't
 * call it failed. */
function underWay(
	detail: string,
	accounts: HubSessionAccountReply["accounts"],
): HubSessionAccountReply {
	return { outcome: "in_progress", accounts, detail, code: "still_switching" };
}

function errorText(error: unknown): string {
	return error instanceof Error ? error.message : String(error);
}

/** The refusal a failed transition becomes. Busy is its own code: it asks the
 * person to wait for the turn, not to try another account. */
function failure(
	error: unknown,
	projectName?: string,
): Exclude<Settled, { kind: "switched" | "scheduled" }> {
	// A switch under way, or one Dure couldn't learn of in time, keeps the
	// press: another press is that same switch, never a second (#2662).
	if (isSwitchNotFailed(error)) {
		const message = errorText(error);
		return {
			kind: "under_way",
			detail: credentialSwitchFailureDescription(message) ?? message,
		};
	}
	// A session Dure is still bringing back says so whole, with its step: a
	// "Could not switch" before it would say the outcome twice (#2662).
	if (isSwitchRecovering(error)) {
		const message = errorText(error);
		return {
			kind: "refused",
			detail: credentialSwitchFailureDescription(message) ?? message,
			code: "failed",
		};
	}
	if (error instanceof DureAgentRuntimeSourceActiveError) {
		return {
			kind: "refused",
			detail: t("sessions.hubAccountSwitch.busy"),
			code: "busy",
		};
	}
	if (isProjectAccountsNotAllowed(error)) {
		return {
			kind: "refused",
			detail: keptForProjects(error) && error instanceof Error ? error.message : t("sessions.hubAccountSwitch.projectAccountsNotAllowed", {
				project: projectName || t("automations.project"),
			}),
			code: "project_accounts_not_allowed",
		};
	}
	if (isProjectAccountsUnreadable(error)) {
		return {
			kind: "refused",
			detail: t("sessions.hubAccountSwitch.projectAccountsUnreadable", {
				project: projectName || t("automations.project"),
			}),
			code: "project_accounts_unreadable",
		};
	}
	if (projectAccountsGoesByOtherApp(error)) {
		// Never replace another computer's key from a phone (#4643 Step B):
		// send the person to the computer with Step A's words.
		return {
			kind: "refused",
			detail: t("sessions.hubAccountSwitch.projectAccountsNotAllowed", {
				project: projectName || t("automations.project"),
			}),
			code: "project_accounts_other_app",
		};
	}
	if (isSharingNotAgreed(error)) {
		return {
			kind: "refused",
			detail: t("sessions.hubAccountSwitch.needsComputer"),
			code: "failed",
		};
	}
	const message = errorText(error);
	if (/\bcredential_reference_unavailable\b/.test(message)) {
		return {
			kind: "refused",
			detail: t("sessions.hubAccountSwitch.accountMissing"),
			code: "account_missing",
		};
	}
	return {
		kind: "refused",
		detail: t("sessions.hubAccountSwitch.failed", {
			error: credentialSwitchFailureDescription(message) ?? message,
		}),
		code: "failed",
	};
}

export function createHubSessionAccountAnswerer(
	ports: SessionAccountPorts,
): (dispatch: HubSessionAccountDispatch) => Promise<void> {
	const presses = new Map<string, Press>();
	const now = ports.now ?? Date.now;

	function projectOf(agent: Agent) {
		return ports
			.projects()
			.find((project) => project.id === agent.projectId);
	}

	/** The registry of the backend that hosts the session, observed when
	 * `observe` and the backend is a remote one; null when no backend hosts
	 * it, it cannot say, or not by `until`. */
	async function readRegistry(agent: Agent, until: number, observe: boolean) {
		const project = projectOf(agent);
		const backendProfileId = agentRuntimeTransitionBackendProfileId(
			agent,
			project,
		);
		if (!backendProfileId) return null;
		const observesHere =
			agentLoginBackendProfileId(agent, project) !== undefined ||
			project?.kind !== "ssh";
		const read = ports
			.registry(backendProfileId, agent.provider, observe && observesHere)
			.catch(() => null);
		return (await watch(read, until)) ?? null;
	}

	/** The remote backend whose logins the session's account moves take,
	 * or undefined when they are this computer's accounts. */
	function remoteBackendOf(agent: Agent) {
		return agentLoginBackendProfileId(agent, projectOf(agent));
	}

	/** The selector's pool (`agentAccountChoices`): null when the session's
	 * logins are a remote backend's and it did not answer, since no list can
	 * then say which login the session is on. */
	function poolOf(
		agent: Agent,
		registry: Awaited<ReturnType<typeof readRegistry>>,
	): AccountChoices | null {
		if (remoteBackendOf(agent) === undefined) {
			const here = projectOf(agent)?.kind !== "ssh";
			return appAccountChoices(
				agent.provider,
				ports.accounts(),
				here ? signedInOnlyRegistry(registry ?? undefined) : undefined,
			);
		}
		return registry && registryLoginChoices(agent.provider, registry);
	}

	/** The refusal for a remote backend that did not say which logins it has. */
	function unreadLogins(agent: Agent): HubSessionAccountReply {
		return refused(
			t("agents.account.hostLoginsFailed", {
				host: remoteBackendOf(agent) ?? "",
			}),
			"failed",
		);
	}

	async function readProjectAccountsFor(agent: Agent, until: number) {
		if (!ports.projectAccounts || !agent.projectId) return null;
		const project = projectOf(agent);
		const backendProfileId = agentRuntimeTransitionBackendProfileId(
			agent,
			project,
		);
		if (!backendProfileId) return null;
		const projectName = project?.name || agent.projectId;
		const read = ports
			.projectAccounts(backendProfileId, agent.projectId)
			.then((res) =>
				res?.restricted || (res?.keptLogins && project?.name)
					? {
							projectId: res.projectId,
							projectName,
							restricted: res.restricted,
							accounts: res.accounts,
							keptLogins: res.keptLogins,
							setTag: projectAccountsSetTag(res),
							canConfirmOutsideProject: ports.authorizeManualMove !== undefined,
						}
					: null,
			)
			.catch(() => null);
		return (await watch(read, until)) ?? null;
	}

	async function choices(
		agent: Agent | undefined,
		until: number,
	): Promise<SessionAccountChoiceReply[] | null> {
		if (!agent) return [];
		const [usage, registry, projectAccounts] = await Promise.all([
			remoteBackendOf(agent) === undefined &&
			sessionAccountUsageObservable(agent, ports.projects())
				? ports.usage(agent.provider).catch(() => null)
				: null,
			readRegistry(agent, until, true),
			readProjectAccountsFor(agent, until),
		]);
		const pool = poolOf(agent, registry);
		return (
			pool &&
			sessionAccountChoices(agent, pool, {
				usage,
				nowSec: now() / 1000,
				agentRan: registry?.agentRan ?? null,
				defaultProviderIdentity: registry?.defaultProviderIdentity,
				projectAccounts,
			})
		);
	}

	function remember(actionId: string, press: Press): void {
		presses.set(actionId, press);
		while (presses.size > REMEMBERED_PRESSES) {
			const oldest = presses.keys().next().value;
			if (oldest === undefined) break;
			presses.delete(oldest);
		}
	}

	async function watch<T>(
		settled: Promise<T>,
		until: number,
	): Promise<T | undefined> {
		let timer: ReturnType<typeof setTimeout> | undefined;
		const stopped = new Promise<undefined>((resolve) => {
			timer = setTimeout(() => resolve(undefined), Math.max(0, until - now()));
		});
		try {
			return await Promise.race([settled, stopped]);
		} finally {
			clearTimeout(timer);
		}
	}

	/** Answer from a press. The agent is read again by id: the switch may have
	 * replaced the session the phone named. */
	async function answer(
		press: Press,
		until: number,
	): Promise<HubSessionAccountReply> {
		const settled = await watch(press.settled, until);
		const agent = ports.agentById(press.agentId);
		if (!settled) {
			return {
				outcome: "in_progress",
				accounts: (await choices(agent, until)) ?? [],
				detail: t("sessions.hubAccountSwitch.stillSwitching"),
				code: "still_switching",
			};
		}
		if (settled.kind === "refused")
			return refused(settled.detail, settled.code);
		if (settled.kind === "under_way")
			return underWay(settled.detail, (await choices(agent, until)) ?? []);
		return {
			outcome: settled.kind,
			accounts: (await choices(agent, until)) ?? [],
		};
	}

	async function decide(
		dispatch: HubSessionAccountDispatch,
		until: number,
	): Promise<HubSessionAccountReply> {
		const request = dispatch.switch;
		// A retry of a press already taken reaches that press, even when the
		// switch has since replaced the session the phone named.
		const earlier = request ? presses.get(request.action_id) : undefined;
		if (earlier) return answer(earlier, until);
		const agent = ports.agentForSession(dispatch.session_id);
		if (!agent) {
			return refused(
				t("sessions.hubAccountSwitch.sessionMissing"),
				"session_missing",
			);
		}
		if (!sessionAccountSwitchable(agent)) {
			return refused(t("sessions.hubAccountSwitch.unsupported"), "unsupported");
		}
		if (!request) {
			const accounts = await choices(agent, until);
			return accounts
				? { outcome: "listed", accounts }
				: unreadLogins(agent);
		}
		// Only a remote backend's registry says which logins a switch takes.
		const pool = poolOf(
			agent,
			remoteBackendOf(agent) === undefined
				? null
				: await readRegistry(agent, until, false),
		);
		if (!pool) return unreadLogins(agent);
		const target = sessionAccountChoices(agent, pool).find(
			(choice) => choice.accountId === request.account_id,
		);
		if (!target) {
			return refused(
				t("sessions.hubAccountSwitch.accountMissing"),
				"account_missing",
			);
		}
		// Naming the account the session runs on asks to stay on it (#3902): a
		// switch that waits for the agent's rest is taken back, and nothing
		// restarts. The session then is where the phone asked it to be, so the
		// answer is the one a switch gets. A change the backend kept that
		// ended is no waiting switch: it keeps its cause on this computer.
		if (target.current) {
			const stay = async (): Promise<Settled> => {
				const waits = (choice: SessionAccountChoiceReply) => choice.pending;
				const making = ports.switching(agent.id);
				if (!making && sessionAccountChoices(agent, pool).some(waits)) {
					await ports.keepAccount(agent.id);
				}
				const kept = ports.agentById(agent.id);
				const listed = kept ? sessionAccountChoices(kept, pool) : [];
				// A switch that still waits, or one made meanwhile, is one this
				// computer is making or changing right now.
				return !making &&
					!listed.some(waits) &&
					listed.some(
						(choice) => choice.current && choice.accountId === target.accountId,
					)
					? { kind: "switched" }
					: {
							kind: "under_way",
							detail: t("sessions.hubAccountSwitch.stillSwitching"),
						};
			};
			const press: Press = {
				agentId: agent.id,
				settled: stay().catch(failure),
			};
			remember(request.action_id, press);
			// Nothing goes on running for a stay, unlike a switch: one that
			// could not be taken back is tried again by the same press.
			void press.settled.then((settled) => {
				if (
					settled.kind === "under_way" &&
					presses.get(request.action_id) === press
				) {
					presses.delete(request.action_id);
				}
			});
			return answer(press, until);
		}
		const project = projectOf(agent);
		const projectName = (project?.name || agent.projectId || "").trim();
		const outsideConfirm = request.confirm_outside_project;
		if (outsideConfirm) {
			const backendProfileId = agentRuntimeTransitionBackendProfileId(
				agent,
				project,
			);
			const staleSettled = () =>
				({
					kind: "refused",
					detail: t("sessions.hubAccountSwitch.projectAccountsNotAllowed", {
						project: projectName || t("automations.project"),
					}),
					code: "project_accounts_not_allowed",
				}) as const;
			if (
				!ports.authorizeManualMove ||
				!ports.projectAccounts ||
				!backendProfileId ||
				!agent.projectId ||
				outsideConfirm.agent_id.trim() !== agent.id ||
				outsideConfirm.project_id.trim() !== agent.projectId ||
				outsideConfirm.project_name.trim() !== projectName
			) {
				const stale = staleSettled();
				return refused(stale.detail, stale.code);
			}
			const raced = presses.get(request.action_id);
			if (raced) return answer(raced, until);
			const readProjectAccounts = ports.projectAccounts;
			const authorize = ports.authorizeManualMove;
			const projectId = agent.projectId;
			let reachedAuthorize = false;
			const runConfirmed = async (): Promise<Settled> => {
				let fresh: ProjectAccountsGetResultV1 | null;
				try {
					const watched = await watch(
						readProjectAccounts(backendProfileId, projectId),
						until,
					);
					if (watched === undefined) {
						return {
							kind: "refused",
							detail: t("sessions.hubAccountSwitch.stillSwitching"),
							code: "screen_silent",
						};
					}
					fresh = watched;
				} catch (cause) {
					if (isProjectAccountsUnreadable(cause)) {
						return {
							kind: "refused",
							detail: t(
								"sessions.hubAccountSwitch.projectAccountsUnreadable",
								{
									project: projectName || t("automations.project"),
								},
							),
							code: "project_accounts_unreadable",
						};
					}
					return staleSettled();
				}
				// The person confirmed this for the agent's project of then.
				if (
					ports.agentById(agent.id)?.projectId !== projectId ||
					!fresh?.restricted ||
					fresh.keptLogins?.some(
						(a) =>
							a.providerId === agent.provider &&
							a.accountId ===
								(request.account_id ?? PROVIDER_DEFAULT_ACCOUNT_ID),
					) ||
					projectAccountsSetTag(fresh) !== outsideConfirm.set_tag
				) {
					return staleSettled();
				}
				reachedAuthorize = true;
				try {
					const result = await authorize(
						backendProfileId,
						agent.id,
						{
							kind: "account",
							providerId: agent.provider,
							accountId: request.account_id ?? PROVIDER_DEFAULT_ACCOUNT_ID,
						},
						(override) =>
							ports.switchAccount(agent.id, request.account_id, override),
					);
					return {
						kind: result.kind === "scheduled" ? "scheduled" : "switched",
					};
				} catch (cause) {
					return failure(cause, projectName);
				}
			};
			// Remember the press before re-reading the project's set so a retry
			// arriving during that read joins this press instead of minting a
			// second permit (#4643 Step B).
			const press: Press = {
				agentId: agent.id,
				settled: runConfirmed(),
			};
			remember(request.action_id, press);
			void press.settled.then(() => {
				if (!reachedAuthorize && presses.get(request.action_id) === press) {
					presses.delete(request.action_id);
				}
			});
			return answer(press, until);
		}
		const press: Press = {
			agentId: agent.id,
			settled: ports.switchAccount(agent.id, request.account_id).then(
				(result): Settled => ({
					kind: result.kind === "scheduled" ? "scheduled" : "switched",
				}),
				(cause) => failure(cause, projectName),
			),
		};
		remember(request.action_id, press);
		return answer(press, until);
	}

	return async (dispatch) => {
		const until = answerBy(dispatch, now());
		let reply: HubSessionAccountReply;
		try {
			reply = await decide(dispatch, until);
		} catch (cause) {
			const settled = failure(cause);
			reply =
				settled.kind === "refused"
					? refused(settled.detail, settled.code)
					: underWay(settled.detail, []);
		}
		await ports.report(dispatch.request_id, reply);
	};
}
