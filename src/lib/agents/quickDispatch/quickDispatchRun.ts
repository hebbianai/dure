// Quick-dispatch pipeline: turns a durable intent (see quickDispatchIntent.ts)
// into a canonical agent run whose pane opens in the active space once the
// spawn completes (pane-less store projection when no space is resolvable or
// the pane cannot open). The exact name and base commit are journaled before
// mutation. A recoverable canonical-run or presentation result leaves that
// same intent pending; terminal failures are journaled without rejecting the
// caller.

import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import {
	type CanonicalAddAgentRunPolicy,
	type CanonicalRunPaneTarget,
	prepareCanonicalAddAgentRun,
	runPreparedCanonicalAddAgentPresenting,
	shouldRetryCanonicalAddAgentAction,
	supportsCanonicalAddAgentRun,
} from "@/lib/agents/addAgentCanonicalRun";
import { quickDispatchAgentId, runRemoteQuickDispatch } from "./quickDispatchRemote";
import { quickDispatchRemoteTarget, sameQuickDispatchRemoteTarget } from "./quickDispatchDefaults";
import { gitExec } from "@/lib/scm/history/git";
import { canonicalAgentNameCandidate } from "@/lib/agents/agentName";
import { serverSignInNeeded } from "@/lib/agents/serverSignIn";
import { suggestAgentDisplayName } from "@/lib/agents/agentDisplayNameState";
import { resolveAgentLaunchCredential } from "@/lib/agents/agentLaunchCredential";
import { agentSpawnRuntime } from "@/lib/agents/agentSpawnRuntime";
import { resolveQuickDispatchBaseRef } from "@/lib/agents/quickDispatch/quickDispatchBaseRef";
import {
	claimQuickDispatchStart,
	completeQuickDispatchIntent,
	failQuickDispatchIntent,
	pinQuickDispatchIntentResolution,
	type QuickDispatchIntentFailureV1,
	type QuickDispatchIntentResolutionV1,
	type QuickDispatchIntentV1,
	type QuickDispatchStarter,
	readQuickDispatchIntents,
	reopenQuickDispatchIntent,
	subscribeQuickDispatchIntents,
} from "@/lib/agents/quickDispatch/quickDispatchIntent";
import {
	deterministicQuickDispatchName,
	repoClaimedAgentNames,
	suggestQuickDispatchName,
} from "@/lib/agents/quickDispatch/quickDispatchNaming";
import { backendIsGoneHere, quickDispatchFailureCode, quickDispatchFailureMessage } from "@/lib/agents/quickDispatch/quickDispatchFailure";
import {
	buildQuickDispatchPrompt,
	MAX_QUICK_DISPATCH_PROMPT_BYTES,
	quickDispatchPromptByteLength,
} from "@/lib/agents/quickDispatch/quickDispatchPrompt";
import {
	loadRepoBranchState,
	type RepoBranchState,
} from "@/lib/agents/repoBranchLoad";
import { t } from "@/lib/i18n";
import { probeSetupCommand, setupShellCommand } from "@/lib/agents/setupRun";
import { listDir, listRemoteDir } from "@/lib/ipc";
import { supportsDureProviderCredentialSpawn } from "@/lib/ipc/dureProviderCredentialProfile";
import { gitExecLocalBounded } from "@/lib/ipc/git";
import { agentNamedWorktree } from "@/lib/scm/worktrees/worktreePlan";
import { agentSpawnInteractionPreference } from "@/lib/agents/agentSpawnInteractionPreference";
import { canLaunchProvider, launchPlatform } from "@/lib/agents/providerCatalog";
import { presentingWindowLabel } from "@/lib/workspace/window/windowLabel";
import { useStore } from "@/store";
import type { AccountProfile, Agent, Project, SshHostConfig } from "@/types";

const BASE_SHA_RESOLUTION_TIMEOUT_MS = 3000;
const GIT_COMMIT_SHA = /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/;

/** Small Error subclass carrying the failure code the intent journal records.
 *  Internal to this module — callers only ever see the resulting journaled
 *  failure code, never this exception. */
class QuickDispatchError extends Error {
	readonly code: string;

	constructor(code: string, message?: string) {
		super(message ?? code);
		this.name = "QuickDispatchError";
		this.code = code;
	}
}

/** Slice of store state the pipeline reads — kept narrow so tests can fake it
 *  without constructing the full app store. */
interface QuickDispatchRunState {
	projects: readonly Project[];
	agents: readonly Agent[];
	accounts: readonly AccountProfile[];
	sshHosts?: readonly SshHostConfig[];
	/** The saved pane preference for this launch. */
	uiPrefs?: { defaultAgentPane?: unknown };
}

// Dependency surface kept explicit so every stage is testable with fakes.
export interface QuickDispatchRunDependencies {
	/** Runs `work` while no other window runs this intent. */
	inTurn: (intentId: string, work: () => Promise<void>) => Promise<void>;
	/** The intent as the journal has it now, or undefined when its start has
	 *  ended, as after another window's turn. */
	pending: (intent: QuickDispatchIntentV1) => QuickDispatchIntentV1 | undefined;
	readState: () => QuickDispatchRunState;
	suggestName: typeof suggestQuickDispatchName;
	deterministicName: typeof deterministicQuickDispatchName;
	/** Branches and linked worktrees the repository already holds. Naming
	 *  must avoid them too: the spawn saga refuses an existing `agent/<name>`
	 *  branch or `.worktrees/<name>` path as `workspace_identity_conflict`. */
	readRepoBranchState: (project: Project) => Promise<RepoBranchState>;
	/** Adopts the late AI suggestion as the spawned agent's display name;
	 *  creation slug, worktree, branch, and session identity stay immutable. */
	suggestDisplayName: (agentId: string, displayName: string) => void;
	resolveBaseRef: (project: Project) => Promise<string>;
	/** Bounded `rev-parse --verify <ref>^{commit}`. An absent result may trigger
	 *  one HEAD resolution; mutation never receives a moving ref. */
	resolveBaseRefSha: (
		project: Project,
		ref: string,
	) => Promise<string | undefined>;
	/** Returns the first pinned name/base/setup authority before mutation. */
	pin: (
		intentId: string,
		resolution: QuickDispatchIntentResolutionV1,
	) => QuickDispatchIntentResolutionV1 | Promise<QuickDispatchIntentResolutionV1>;
	/** Raw probed command (e.g. "pnpm install"), unwrapped — the pipeline
	 *  applies `setupShellCommand` itself so every caller wraps identically. */
	probeSetup: (project: Project) => Promise<string | null>;
	/** Where the spawned agent's pane should open — the space active at
	 *  presentation time. `null` (no space resolvable) means the run projects
	 *  into the store only and the agent appears in Work. */
	resolvePaneTarget: () => CanonicalRunPaneTarget | null;
	/** Null when the app starts the agent itself, with `runRemote`. */
	prepareCanonical: typeof prepareCanonicalAddAgentRun;
	/** Returns who the first attempt found starts the agent. */
	claimStart: (
		intentId: string,
		starter: QuickDispatchStarter,
	) => QuickDispatchStarter | Promise<QuickDispatchStarter>;
	runPreparedCanonical: typeof runPreparedCanonicalAddAgentPresenting;
	runRemote: typeof runRemoteQuickDispatch;
	complete: (intentId: string) => void | Promise<void>;
	fail: (
		intentId: string,
		failure: QuickDispatchIntentFailureV1,
	) => void | Promise<void>;
	nowMs: () => number;
	delay: (ms: number) => Promise<void>;
}

/** Bounded ref → commit resolution for the default dependencies. Wrapped in
 *  its own try/catch so a rejection (not just a non-zero exit) still yields
 *  `undefined` rather than propagating. */
async function resolveBaseRefShaBounded(
	project: Project,
	ref: string,
): Promise<string | undefined> {
	try {
		const result = await (project.kind === "ssh" ? gitExec(project, ["rev-parse", "--verify", `${ref}^{commit}`]) : gitExecLocalBounded(
			project.path,
			["rev-parse", "--verify", `${ref}^{commit}`],
			BASE_SHA_RESOLUTION_TIMEOUT_MS,
		));
		const sha = result.stdout.trim();
		return result.code === 0 && GIT_COMMIT_SHA.test(sha) ? sha : undefined;
	} catch {
		return undefined;
	}
}

/** The pane target for a fresh dispatch is whatever space is active when the
 *  spawn completes; `null` when no space is resolvable (the presenting runner
 *  then projects into the store only). The window is this one when it shows
 *  the space — a desktop torn out into its own window presents there, not in
 *  main, or the presentation guard refuses it and the pane never opens. */
function resolveActiveSpacePaneTarget(): CanonicalRunPaneTarget | null {
	const state = useStore.getState();
	const space = state.spaces.find(
		(candidate) => candidate.id === state.activeSpaceId,
	);
	return space
		? {
				spaceId: space.id,
				windowLabel: presentingWindowLabel(
					space,
					getCurrentWebviewWindow().label,
				),
			}
		: null;
}

const defaultDependencies: QuickDispatchRunDependencies = {
	// A window that closes lets go of its locks.
	inTurn: async (intentId, work) => {
		const locks = globalThis.navigator?.locks;
		await (locks ? locks.request(`dure:quick-dispatch-run:${intentId}`, { mode: "exclusive" }, work) : work());
	},
	pending: ({ intentId }) =>
		readQuickDispatchIntents().find((one) => one.intentId === intentId && one.state === "pending"),
	readState: () => useStore.getState(),
	suggestName: suggestQuickDispatchName,
	deterministicName: deterministicQuickDispatchName,
	readRepoBranchState: (project) => loadRepoBranchState(project, useStore.getState().sshHosts),
	suggestDisplayName: suggestAgentDisplayName,
	resolveBaseRef: (project) =>
		resolveQuickDispatchBaseRef((args, timeoutMs) =>
			project.kind === "ssh" ? gitExec(project, args) : gitExecLocalBounded(project.path, args, timeoutMs),
		),
	resolveBaseRefSha: resolveBaseRefShaBounded,
	pin: pinQuickDispatchIntentResolution,
	probeSetup: (project) => {
		const host = useStore.getState().sshHosts.find((host) => host.id === project.sshHostId);
		if (project.kind === "ssh" && !host) throw new Error("quick_dispatch_ssh_host_unavailable");
		return probeSetupCommand((p) => host ? listRemoteDir(host, p, true) : listDir(p, true), project.path);
	},
	resolvePaneTarget: resolveActiveSpacePaneTarget,
	prepareCanonical: prepareCanonicalAddAgentRun,
	claimStart: claimQuickDispatchStart,
	runPreparedCanonical: runPreparedCanonicalAddAgentPresenting,
	runRemote: runRemoteQuickDispatch,
	complete: completeQuickDispatchIntent,
	fail: failQuickDispatchIntent,
	nowMs: () => Date.now(),
	delay: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
};

/** The backend answered that the start goes on past the time of one request, as
 *  a first Claude chat does that downloads its runtime over a slow line. Asking
 *  again waits for the same start, so it is no failed attempt. A step that
 *  hangs answers the same, so START_LIMIT_MS ends it. */
const startGoesOn = (cause: unknown): boolean =>
	(cause as { code?: unknown } | null)?.code === "backend_request_deadline_exceeded";

function isPromptDeliveryUncertain(cause: unknown): boolean {
	return (
		typeof cause === "object" &&
		cause !== null &&
		(cause as { code?: unknown }).code === "agent_run_prompt_uncertain"
	);
}

/** Failed attempts of one start within one pipeline run. The idempotency key
 *  makes re-applying safe; the bound makes a permanently failing backend
 *  (e.g. a host that dies on every spawn, 2026-08-31) terminate in a
 *  journaled failure instead of a forever-pending intent whose overlay row
 *  spins for tens of minutes. */
const MAX_FAILED_ATTEMPTS = 3;
const SAME_INTENT_RETRY_DELAY_MS = 1500;
/** How long a start may go on since it was journaled, also over restarts of the
 *  app. The longest step that ends by itself is the download of Claude's chat
 *  runtime, after 30 minutes. */
const START_LIMIT_MINUTES = 40;

const startTimedOut = (host: string | null): string =>
	host === null
		? t("agents.quickDispatch.startTimedOut", { minutes: START_LIMIT_MINUTES })
		: t("agents.quickDispatch.startTimedOutOn", { minutes: START_LIMIT_MINUTES, host });

/** The name of the SSH host a start goes to; null for this computer. */
function startHostName(
	{ remoteTarget }: QuickDispatchIntentV1,
	deps: QuickDispatchRunDependencies,
): string | null {
	if (!remoteTarget) return null;
	const host = (deps.readState().sshHosts ?? []).find(({ id }) => id === remoteTarget.hostId);
	return host?.name || remoteTarget.host;
}

/** Assembles and starts a canonical background run from a durable intent.
 *  Never rejects — every failure, expected or not, marks the intent failed
 *  with a code instead of throwing out of this function. */
async function runIntent(
	intent: QuickDispatchIntentV1,
	deps: QuickDispatchRunDependencies,
): Promise<string | undefined> {
	try {
		const state = deps.readState();
		const project = state.projects.find(
			(candidate) => candidate.id === intent.projectId,
		);
		if (!project) {
			throw new QuickDispatchError("quick_dispatch_project_unavailable", t("agents.quickDispatch.projectGone"));
		}
		if (!sameQuickDispatchRemoteTarget(intent.remoteTarget, quickDispatchRemoteTarget(project, state.sshHosts ?? []))) {
			throw new QuickDispatchError(
				"quick_dispatch_target_changed",
				t("agents.quickDispatch.targetChanged"),
			);
		}
		if (!canLaunchProvider(intent.providerId, launchPlatform(project.kind === "ssh"))) {
			throw new QuickDispatchError("quick_dispatch_capability_unavailable", t("work.new.noTurnEndOnWindows"));
		}
		const useWorktree = intent.useWorktree !== false;
		const credential = resolveAgentLaunchCredential({
			provider: intent.providerId,
			// Legacy intents predate this field and launched on the provider
			// default, so absence must retain that exact behavior rather than
			// following a mutable global account pointer during boot resume.
			requestedAccountId: intent.accountId ?? null,
			accounts: state.accounts,
		});
		if (
			credential.account &&
			!supportsDureProviderCredentialSpawn(intent.providerId)
		) {
			throw new QuickDispatchError("quick_dispatch_capability_unavailable", t("agents.quickDispatch.useFullDialog"));
		}
		const prompt = buildQuickDispatchPrompt(
			intent.promptText,
			intent.attachmentPaths,
		);
		if (
			quickDispatchPromptByteLength(prompt) > MAX_QUICK_DISPATCH_PROMPT_BYTES
		) {
			throw new QuickDispatchError("quick_dispatch_prompt_too_large", t("agents.quickDispatch.promptTooLong"));
		}
		// Pin deterministic identity in every language; AI naming only updates
		// the display title after launch and never delays worktree creation.
		let suggestedDisplayName: Promise<string> | null = null;
		// Keep the person's words for display, even when they cannot name a branch.
		let agentName = intent.resolvedName ?? canonicalAgentNameCandidate(intent.typedName ?? "") ?? "";
		if (!agentName) {
			// Isolated launches must also avoid branches and worktrees left by
			// deleted agents. Project-root launches only need an unused agent name.
			const takenNames = [
				...state.agents
					.filter((agent) => agent.projectId === project.id)
					.map((agent) => agent.name),
				...(useWorktree
					? repoClaimedAgentNames(
							await deps.readRepoBranchState(project),
							project.path,
						)
					: []),
			];
			// ponytail: remote naming uses the deterministic name until a remote naming API exists.
			suggestedDisplayName = project.kind === "ssh" || intent.typedName ? null : deps.suggestName({
				prompt: intent.promptText,
				providerId: intent.providerId,
				projectPath: project.path,
				takenNames,
			}).catch(() => "");
			agentName = deps.deterministicName({
				prompt: intent.promptText,
				providerId: intent.providerId,
				takenNames,
			});
		}

		// Resolve (or reuse) every derived launch input before the destructive
		// boundary, then let the journal's first writer choose the authority. A
		// crash between here and `deps.complete` must resume onto the exact
		// same request instead of re-deriving a possibly different one.
		let baseSha = useWorktree ? intent.resolvedBaseSha : null;
		if (useWorktree && !baseSha) {
			const resolvedRef = await deps.resolveBaseRef(project);
			baseSha = await deps.resolveBaseRefSha(project, resolvedRef);
			if (!baseSha && resolvedRef !== "HEAD") {
				baseSha = await deps.resolveBaseRefSha(project, "HEAD");
			}
			if (!baseSha) {
				throw new QuickDispatchError("quick_dispatch_base_commit_unavailable", t("agents.quickDispatch.noCommit"));
			}
		}
		// Share the same Default agent pane choice as other new panes.
		const interactionPreference = agentSpawnInteractionPreference(state.uiPrefs);
		let setupCommand = useWorktree ? intent.resolvedSetupCommand : null;
		if (setupCommand === undefined) {
			// A PTY-pinned dispatch runs in a terminal regardless of provider,
			// so it probes setup exactly like the native-only providers do.
			const probed =
				intent.runSetup === false ||
				agentSpawnRuntime(intent.providerId, state.uiPrefs) === "chat"
					? null
					: await deps.probeSetup(project);
			setupCommand = probed ? setupShellCommand(probed) : null;
		}
		const pinned = await deps.pin(intent.intentId, {
			resolvedName: agentName,
			resolvedBaseSha: baseSha ?? null,
			resolvedSetupCommand: setupCommand,
		});
		agentName = pinned.resolvedName;
		baseSha = pinned.resolvedBaseSha;
		setupCommand = pinned.resolvedSetupCommand;

		const paneTarget = deps.resolvePaneTarget();
		const runPolicy: CanonicalAddAgentRunPolicy = {
			project,
			agentName,
			provider: intent.providerId,
			accountId: credential.accountId ?? null,
			...(credential.account ? { account: credential.account } : {}),
			useWorktree,
			...(useWorktree && baseSha
				? { worktreePlan: {
					...agentNamedWorktree(project.path, agentName),
					mode: "new-branch",
					action: "create-new-branch",
					baseRef: baseSha,
					branchExists: false,
				} }
				: {}),
			setupCommand,
			actionId: intent.intentId,
			prompt,
			...(intent.model ? { model: intent.model } : {}),
			...(intent.effort ? { effort: intent.effort } : {}),
			...(intent.permissionOverride
				? { permissionOverride: intent.permissionOverride }
				: {}),
			...(interactionPreference ? { interactionPreference } : {}),
		} as const;
		if (project.kind === "local" && !supportsCanonicalAddAgentRun(runPolicy)) {
			throw new QuickDispatchError("quick_dispatch_capability_unavailable", t("agents.quickDispatch.useFullDialog"));
		}
		// Same-intent retry: the backend saga is idempotent on actionId, so
		// re-running is convergent. Failures are bounded and then fall through
		// to the journaled failure below — a spawn that fails every time must
		// end as a visible failure, never a forever-pending row.
		let spawnedAgentId: string | undefined;
		// An agent the app began before its Host had a backend stays the app's.
		const begunByApp =
			intent.startedBy === "app" ||
			deps
				.readState()
				.agents.some(({ id }) => id === quickDispatchAgentId(intent.intentId));
		for (let failures = 0; ; ) {
			try {
				const prepared = begunByApp
					? null
					: await deps.prepareCanonical(runPolicy);
				const starter = await deps.claimStart(
					intent.intentId,
					prepared ? "backend" : "app",
				);
				if (starter === "app") {
					spawnedAgentId = (
						await deps.runRemote(
							intent.typedName && intent.typedName !== agentName
								? { ...runPolicy, displayName: intent.typedName }
								: runPolicy,
							paneTarget,
							intent.remoteTarget!,
						)
					).id;
				} else if (prepared) {
					spawnedAgentId = (
						await deps.runPreparedCanonical(prepared, paneTarget)
					).run?.agentId;
				} else {
					// The backend may hold a Run of this dispatch, and the Host no
					// longer leads to one backend.
					throw new QuickDispatchError(
						"quick_dispatch_target_changed",
						t("agents.quickDispatch.targetChanged"),
					);
				}
				break;
			} catch (cause) {
				if (startGoesOn(cause)) {
					if (deps.nowMs() - intent.createdAtMs >= START_LIMIT_MINUTES * 60_000) {
						throw new QuickDispatchError("quick_dispatch_start_timed_out", startTimedOut(startHostName(intent, deps)));
					}
				} else {
					failures += 1;
					const another = shouldRetryCanonicalAddAgentAction(cause) && !backendIsGoneHere(cause);
					if (!another || failures >= MAX_FAILED_ATTEMPTS) throw cause;
				}
				await deps.delay(SAME_INTENT_RETRY_DELAY_MS);
			}
		}
		await deps.complete(intent.intentId);
		if (suggestedDisplayName && spawnedAgentId) {
			// Fire-and-forget: the dispatch is already complete; a late (or
			// failed) suggestion only means the deterministic slug stays.
			void suggestedDisplayName
				.then((displayName) => {
					if (displayName && displayName !== agentName) {
						deps.suggestDisplayName(spawnedAgentId, displayName);
					}
				})
				.catch(() => {});
		}
		return spawnedAgentId;
	} catch (cause) {
		// Journaling the failure must never itself become a rejection — the
		// intent journal (quickDispatchIntent.ts) can throw on storage edge
		// cases (not-found / too-large / commit-failed / storage-unavailable),
		// and `runQuickDispatch`'s contract is "always resolves" (see module
		// header). Log and swallow rather than propagate, matching
		// delegateOnceRuntime.ts's resume guard and spawnResume.ts's
		// finishStale guard.
		const signIn = serverSignInNeeded(cause);
		try {
			await deps.fail(intent.intentId, {
				code: quickDispatchFailureCode(cause),
				message: signIn ?? quickDispatchFailureMessage(cause, startHostName(intent, deps)),
				atMs: deps.nowMs(),
				...(isPromptDeliveryUncertain(cause) ? { doNotReplay: true as const } : {}),
			});
		} catch (journalCause) {
			console.error(
				`[quickDispatch] failed to journal failure for ${intent.intentId}`,
				journalCause,
			);
		}
	}
}

const running = new Map<string, Promise<string | undefined>>();

/** Runs one dispatch. One that is still running is joined, not run again: a
 *  second run could outlive the intent the first completes. Of several windows
 *  one runs it at a time. The others wait, and go on with it when that window
 *  closes before the end. */
export function runQuickDispatch(
	intent: QuickDispatchIntentV1,
	deps: QuickDispatchRunDependencies = defaultDependencies,
): Promise<string | undefined> {
	const { intentId } = intent;
	const current = running.get(intentId);
	if (current) return current;
	let agentId: string | undefined;
	const run = deps
		.inTurn(intentId, async () => {
			const pending = deps.pending(intent);
			if (pending) agentId = await runIntent(pending, deps);
		})
		.then(() => agentId)
		.finally(() => running.delete(intentId));
	running.set(intentId, run);
	return run;
}

/** Starts a request again that failed, or joins the start under way. */
export async function retryQuickDispatch(intentId: string): Promise<string | undefined> {
	return runQuickDispatch(await reopenQuickDispatchIntent(intentId));
}

/** How long a start in the journal is left to the window that wrote it. It has
 *  the start in its turn at once, so one that is free after this has nobody. */
const ADOPT_AFTER_MS = 5_000;

/** What following needs, separate from the run pipeline's own dependencies so
 *  tests can inject a fake `run`. */
export interface QuickDispatchFollowDependencies {
	readIntents: () => readonly QuickDispatchIntentV1[];
	subscribe: (listener: () => void) => () => void;
	run: (intent: QuickDispatchIntentV1) => Promise<unknown>;
}

const defaultFollowDependencies: QuickDispatchFollowDependencies = {
	readIntents: readQuickDispatchIntents,
	subscribe: subscribeQuickDispatchIntents,
	run: runQuickDispatch,
};

/** The main window's part: it runs every start in the journal that was cut
 *  when the app last closed, and from then on those of a window that closes
 *  before its start has ended. Age is not lifecycle authority: the canonical
 *  Run decides whether a start completed, goes on or failed. Returns the end
 *  of it. */
export function followQuickDispatchIntents(
	deps: QuickDispatchFollowDependencies = defaultFollowDependencies,
): () => void {
	const adopt = () => {
		for (const intent of deps.readIntents()) {
			if (intent.state !== "pending") continue;
			// runQuickDispatch journals its own failures; one intent's unexpected
			// rejection must not keep the others from running.
			deps.run(intent).catch((cause: unknown) => {
				console.error(`[quickDispatch follow] ${intent.intentId} failed`, cause);
			});
		}
	};
	let timer: ReturnType<typeof setTimeout> | undefined;
	const unsubscribe = deps.subscribe(() => {
		clearTimeout(timer);
		timer = setTimeout(adopt, ADOPT_AFTER_MS);
	});
	adopt();
	return () => {
		unsubscribe();
		clearTimeout(timer);
	};
}
