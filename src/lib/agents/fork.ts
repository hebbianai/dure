import { nanoid } from "nanoid";
import { runCanonicalAddAgentPresenting } from "@/lib/agents/addAgentCanonicalRun";
import {
	repoClaimedAgentNames,
	uniqueAgentName,
} from "@/lib/agents/quickDispatch/quickDispatchNaming";
import { loadRepoBranchState } from "@/lib/agents/repoBranchLoad";
import {
	backendProfileDeclares,
	listDureBackendProfilesIfAny,
} from "@/lib/ipc/dureBackendProfiles";
import {
	defaultBranchName,
	planWorktree,
	worktreePlanRefusal,
} from "@/lib/scm/worktrees/worktreePlan";
import { CONVERSATION_FORK_CAPABILITY } from "../../../cli/lib/contracts/agent-spawn-fork.mjs";
import { agentLoginAccount } from "@/lib/agents/agentAccountChoices";
import { conversationHistoryCredentialProfile } from "@/lib/agents/agentConversationHistory";
import {
	agentCredentialReferenceId,
	initialAgentRuntimeBinding,
} from "@/lib/agents/agentLaunchCredential";
import { provisionAgentWorktree } from "@/lib/agents/agentWorktreeProvision";
import { registerAgentDurably } from "@/lib/agents/durableAgentRegistration";
import { providerForkInheritsConversation } from "@/lib/agents/providerForkCapability";
import {
	ProviderCredentialUnsupportedError,
	providerConversationForkStrategy,
	providerRunCmd,
	providerSupportsAccountProfiles,
} from "@/lib/agents/providers";
import { preflightRemoteAccountLaunch } from "@/lib/agents/remoteAccountOverlay";
import { t } from "@/lib/i18n";
import {
	type Conversation,
	copyClaudeSession,
	copyClaudeSessionCommand,
	hostToOpts,
	listConversations,
	sshExecOnce,
	sshListConversations,
} from "@/lib/ipc";
import { startManagedAgentFirstSession } from "@/lib/sessions/launch/managedAgentFirstStart";
import { ensureProviderLaunchDefaultsProjection } from "@/lib/settings/providerLaunchDefaults";
import { sshAgentLaunchFeatures } from "@/lib/settings/providerLaunchFeatures";
import { useStore } from "@/store";
import type { Agent, Provider } from "@/types";

/** Fork the committed branch, carrying history only when the provider can
 * give the new terminal its own independent conversation. */
export async function forkAgent(
	sourceId: string,
	provider: Provider,
): Promise<Agent> {
	const st = useStore.getState();
	const src = st.agents.find((a) => a.id === sourceId);
	if (!src) throw new Error(t("common.agentNotFound"));
	const project = st.projects.find((p) => p.id === src.projectId);
	if (!project) throw new Error(t("common.projectNotFound"));
	if (!project.isRepo) throw new Error(t("agents.worktree.notGitRepo"));
	const host =
		project.kind === "ssh"
			? st.sshHosts.find((h) => h.id === project.sshHostId)
			: undefined;
	if (project.kind === "ssh" && !host)
		throw new Error(t("common.sshHostNotFound"));
	const inheritedCredentialId =
		provider === src.provider ? agentCredentialReferenceId(src) : undefined;
	if (inheritedCredentialId && !providerSupportsAccountProfiles(provider)) {
		throw new ProviderCredentialUnsupportedError(provider);
	}
	const inheritedAccount = inheritedCredentialId
		? agentLoginAccount(src, project, st.accounts)
		: undefined;
	if (inheritedCredentialId && !inheritedAccount) {
		throw new Error(
			`credential reference is unavailable: ${inheritedCredentialId}`,
		);
	}
	// The target provider and credential overlay must be ready before the first
	// remote worktree mutation. A failed remote preflight leaves no fork behind.
	if (project.kind === "ssh") {
		await preflightRemoteAccountLaunch(
			host!,
			provider,
			src.worktreePath,
			inheritedAccount,
			{ requireCredential: Boolean(inheritedAccount) },
		);
	}
	const conversationFork = providerForkInheritsConversation(
		src.provider,
		provider,
	)
		? providerConversationForkStrategy(provider)
		: undefined;
	// A managed pane already has a Host-projected identity. Re-scanning the cwd
	// and choosing its newest record can select a sibling pane's conversation.
	// Compatibility records written before readiness existed may carry only the
	// exact id; an explicit pending/unavailable or mismatched projection blocks.
	let sourceConversationId: string | undefined;
	if (conversationFork) {
		const managed = src.runtimeBinding?.runtime === "hmux_managed_v1";
		const structured = src.interactionProfile?.kind === "structured_protocol";
		if (managed || structured) {
			sourceConversationId = src.conversationId?.trim() || undefined;
			const readiness = src.conversationIdentity;
			if (
				!sourceConversationId ||
				(managed &&
					readiness !== undefined &&
					(readiness.state !== "ready" ||
						readiness.conversationId !== sourceConversationId))
			) {
				throw new Error("fork_source_conversation_identity_required");
			}
		} else {
			let conversations: Conversation[] = [];
			try {
				const credentialProfile = conversationHistoryCredentialProfile({
					agent: src,
					accounts: st.accounts,
					remote: project.kind === "ssh",
				});
				conversations =
					project.kind === "local"
						? await listConversations(
								src.worktreePath,
								provider,
								credentialProfile,
							)
						: await sshListConversations({
								connectOpts: hostToOpts(host!),
								cwd: src.worktreePath,
								provider,
								credentialProfile,
							});
			} catch {
				// A same-provider fork must never silently degrade to a fresh session.
			}
			sourceConversationId = conversations[0]?.id.trim() || undefined;
			if (!sourceConversationId) {
				throw new Error("fork_source_conversation_identity_required");
			}
		}
	}

	// 이름 중복 회피: claude-1-fork, claude-1-fork-2, …
	const base = `${src.name}-fork`;
	const takenNames = st.agents
		.filter((a) => a.projectId === project.id)
		.map((a) => a.name);

	const baseRef =
		src.branch && src.branch !== "(detached)" ? src.branch : undefined;
	// Once all local backends support conversation forks, remove the capability
	// check. SSH and inherited terminal environments still need the desktop path.
	if (
		project.kind === "local" &&
		!src.terminalEnv &&
		(!sourceConversationId ||
			backendProfileDeclares(
				"local",
				await listDureBackendProfilesIfAny(),
				CONVERSATION_FORK_CAPABILITY,
			))
	) {
		// A removed fork leaves its branch behind, and the Run needs a new one.
		const repo = await loadRepoBranchState(project, st.sshHosts);
		const agentName = uniqueAgentName(base, [
			...takenNames,
			...repoClaimedAgentNames(repo, project.path),
		]);
		const worktreePlan = planWorktree({
			repoPath: project.path,
			agentName,
			branch: defaultBranchName(agentName),
			mode: "new-branch",
			baseRef,
			...repo,
		});
		const refusal = worktreePlanRefusal(worktreePlan);
		if (refusal) throw new Error(refusal);
		const result = await runCanonicalAddAgentPresenting(
			{
				project,
				agentName,
				provider,
				accountId: inheritedCredentialId ?? null,
				account:
					inheritedAccount && inheritedCredentialId
						? { ...inheritedAccount, id: inheritedCredentialId }
						: undefined,
				useWorktree: true,
				worktreePlan,
				setupCommand: null,
				interactionPreference: "native_cli",
				...(sourceConversationId && {
					providerConversationFork: {
						sourceConversationRef: sourceConversationId,
					},
				}),
				actionId: nanoid(),
			},
			null,
		);
		const agent =
			result &&
			useStore.getState().agents.find((a) => a.id === result.run.agentId);
		if (!agent) throw new Error(t("common.agentNotFound"));
		return agent;
	}

	const forkConversationId =
		provider === src.provider && conversationFork === "native_fork"
			? globalThis.crypto?.randomUUID?.()
			: undefined;
	if (
		provider === src.provider &&
		conversationFork === "native_fork" &&
		!forkConversationId
	) {
		throw new Error("secure_random_uuid_unavailable");
	}

	const name = uniqueAgentName(base, takenNames);

	// 1) 소스 브랜치에서 새 워크트리 생성 (미커밋 변경은 넘어가지 않는다)
	const { path: wtPath, branch } = await provisionAgentWorktree({
		project,
		name,
		useWorktree: true,
		baseRef,
		sshHosts: st.sshHosts,
	});

	// 2) 같은 프로바이더면 위에서 고정한 소스 대화를 분기해서 첫 스폰 명령으로 지정
	let pendingCmd: string | undefined;
	let conversationId: string | undefined;
	let started = false;
	if (conversationFork && sourceConversationId) {
		if (conversationFork === "copy_and_flag") {
			if (project.kind === "local") {
				await copyClaudeSession(src.worktreePath, wtPath, sourceConversationId);
			} else {
				const cmd = await copyClaudeSessionCommand(
					src.worktreePath,
					wtPath,
					sourceConversationId,
				);
				const r = await sshExecOnce(hostToOpts(host!), cmd);
				if (r.code !== 0) throw new Error((r.stdout + r.stderr).trim());
			}
		}
		pendingCmd =
			project.kind === "local"
				? providerRunCmd(provider, {
						convId: sourceConversationId,
						fork: true,
						forkConversationId,
					})
				: providerRunCmd(provider, {
						convId: sourceConversationId,
						fork: true,
						forkConversationId,
						account: inheritedAccount,
					});
		// Only adapters that accept our new identity may seed it at launch.
		// Codex/Claude generate the child identity themselves; persisting the
		// source ID here would alias two managed panes until the first hook.
		conversationId = forkConversationId;
		started = true;
	}

	// An SSH Agent keeps the launch features turned on when it is registered.
	if (project.kind === "ssh") {
		await ensureProviderLaunchDefaultsProjection().catch(() => undefined);
	}
	const id = `agent-${nanoid(8)}`;
	const agent: Agent = {
		id,
		name,
		provider,
		projectId: project.id,
		worktreePath: wtPath,
		branch,
		sessionId: id,
		sessionKind: project.kind === "local" ? "pty" : "ssh",
		runtimeBinding: initialAgentRuntimeBinding({
			project,
			sessionId: id,
			credentialId: inheritedCredentialId,
		}),
		started,
		pendingCmd,
		terminalEnv: src.terminalEnv,
		accountId:
			provider === src.provider ? (inheritedCredentialId ?? null) : undefined,
		credentialId: inheritedCredentialId,
		conversationId,
		...(pendingCmd ? { forkedFromConversationId: sourceConversationId } : {}),
		...sshAgentLaunchFeatures(project, provider, useStore.getState()),
	};
	const registered = await registerAgentDurably(agent, project);
	useStore.setState((state) => ({
		agentActivity: {
			...state.agentActivity,
			[registered.id]: state.agentActivity[registered.id] ?? "connecting",
		},
	}));
	// A pane only attaches, so the fork's session is created here, for every
	// surface that forks. When the start fails the fork stays, with its worktree
	// and first command, and its pane offers the start again.
	await startManagedAgentFirstSession(registered.id).catch((cause) => {
		console.warn("[fork] the fork's session did not start", cause);
	});
	return (
		useStore.getState().agents.find((agent) => agent.id === registered.id) ??
		registered
	);
}
