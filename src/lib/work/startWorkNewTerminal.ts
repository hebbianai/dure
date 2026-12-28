import {
	isProviderEffortSelection,
	isProviderModelSelection,
} from "../../../cli/lib/contracts/provider-launch-selection.mjs";
import { resolveAgentLaunchCredential } from "@/lib/agents/agentLaunchCredential";
import { remoteAccountDir } from "@/lib/agents/providers";
import { providerLaunchPermissionOverrides } from "@/lib/agents/providerPermissions";
import {
	quickDispatchRemoteTarget,
	sameQuickDispatchRemoteTarget,
} from "@/lib/agents/quickDispatch/quickDispatchDefaults";
import {
	beginQuickDispatchIntent,
	canRetryQuickDispatchFailure,
	QuickDispatchIntentChanged,
	type QuickDispatchIntentV1,
	type QuickDispatchRemoteTarget,
	readQuickDispatchIntents,
	reopenQuickDispatchIntent,
	waitingForServerSignIn,
	takeFailedQuickDispatchIntent,
} from "@/lib/agents/quickDispatch/quickDispatchIntent";
import {
	buildQuickDispatchPrompt,
	MAX_QUICK_DISPATCH_PROMPT_BYTES,
	quickDispatchPromptByteLength,
} from "@/lib/agents/quickDispatch/quickDispatchPrompt";
import { quickDispatchAgentId } from "@/lib/agents/quickDispatch/quickDispatchRemote";
import { retryQuickDispatch, runQuickDispatch } from "@/lib/agents/quickDispatch/quickDispatchRun";
import { sameSshHostOperationalIdentity } from "@/lib/agents/resourceOperationalIdentity";
import { describeExternalFileDropError } from "@/lib/files/externalFileDrop";
import { saveSessionFiles } from "@/lib/files/sessionFileTransfer";
import { t } from "@/lib/i18n";
import { supportsDureProviderCredentialSpawn } from "@/lib/ipc/dureProviderCredentialProfile";
import { markOnboardingDismissed } from "@/lib/onboarding/onboardingEntry";
import { resolveBaseCommit, WORKTREE_BASE_INVALID } from "@/lib/scm/worktrees/baseCommit";
import { type ComposerDraft, draftAt, useComposerDrafts } from "@/lib/team/composerDrafts";
import { showErrorToast } from "@/lib/toast";
import { useStore } from "@/store";
import { workRowKeyOf } from "./agentInWork";
import { chosenCheckout, newAgentFolder, usesIsolatedWorktree } from "./newAgentCheckout";
import { NEW_AGENT_DRAFT, type NewAgentChoices } from "./newAgentDraft";
import { useWorkConversationStore } from "./workConversationStore";
import { useWorkNewStore } from "./workNewStore";
import {
	rememberSignInFiles,
	sameTerminalDestination,
	sameTerminalSettings,
	uploadedPath,
} from "./workNewSignIn";

function unsupported(choices: NewAgentChoices): string | undefined {
	const { provider, accountId, permission, model, effort } = choices;
	const checkout = chosenCheckout(choices);
	if (checkout.kind === "existing" || (checkout.kind === "new" && checkout.baseBranch))
		return t("work.new.terminalCheckout");
	if (choices.reportsTo) return t("work.new.terminalReportsTo");
	if (
		choices.accountChoice === "automatic" ||
		(accountId !== null && !supportsDureProviderCredentialSpawn(provider))
	)
		return t("agents.chat.runtimeRepair.signInCause");
	try {
		const { account } = resolveAgentLaunchCredential({
			provider,
			requestedAccountId: accountId,
			accounts: useStore.getState().accounts,
		});
		if (account) remoteAccountDir(account);
	} catch {
		return t("agents.chat.runtimeRepair.signInCause");
	}
	if (permission !== "inherit" && !providerLaunchPermissionOverrides(provider).includes(permission))
		return t("work.new.terminalSetting", { setting: t("work.place.pick.permissions") });
	if (model !== null && !isProviderModelSelection(model)) return t("agents.catalog.customModelInvalid");
	if (effort !== null && !isProviderEffortSelection(effort))
		return t("work.new.terminalSetting", { setting: t("work.place.pick.effort") });
}

function checkSize(prompt: string) {
	if (quickDispatchPromptByteLength(prompt) > MAX_QUICK_DISPATCH_PROMPT_BYTES)
		throw new Error(t("agents.quickDispatch.promptTooLong"));
}

const currentDraft = () => draftAt(useComposerDrafts.getState(), NEW_AGENT_DRAFT);
const changeDraft = (patch: Partial<ComposerDraft>) =>
	useComposerDrafts.getState().change(NEW_AGENT_DRAFT, () => patch);

function showAgent(id: string) {
	const agent = useStore.getState().agents.find((one) => one.id === id);
	if (!agent || !useWorkNewStore.getState().open) return;
	markOnboardingDismissed();
	useWorkNewStore.getState().close();
	useWorkConversationStore.getState().select(workRowKeyOf(agent));
}

/** A retry can also be for an older entry beside an unrelated draft. */
export async function retryWorkTerminal(intentId: string) {
	const { choices, attempt } = useWorkNewStore.getState();
	const draft = currentDraft();
	if (draft.sending || attempt) return;
	changeDraft({ sending: true });
	const owned = currentDraft();
	try {
		const id = await retryQuickDispatch(intentId);
		if (
			id &&
			!draft.body &&
			!draft.files.length &&
			choices === useWorkNewStore.getState().choices &&
			currentDraft() === owned
		)
			showAgent(id);
	} catch {
		// It can have been dismissed, finished or marked uncertain in another window.
		const entry = readQuickDispatchIntents().find((one) => one.intentId === intentId);
		if (
			choices === useWorkNewStore.getState().choices &&
			entry &&
			canRetryQuickDispatchFailure(entry.failure)
		)
			showErrorToast(t("work.new.recoverySaveFailed"));
	} finally {
		if (currentDraft().sending) changeDraft({ sending: false });
	}
}

async function saveTerminalFiles(
	files: ComposerDraft["files"],
	target: QuickDispatchRemoteTarget,
	intentId?: string,
) {
	const existing = files.map((file) => uploadedPath(file, target, intentId));
	const added = files.flatMap(({ fileName, dataB64 }, index) => {
		if (existing[index]) return [];
		if (dataB64 === undefined) throw new Error(t("agents.chat.attachmentUnavailable"));
		return [{ fileName, dataB64 }];
	});
	const saved = added.length ? await saveSessionFiles(target.hostId, added) : [];
	let next = 0;
	return existing.map((path) => path ?? saved[next++]);
}

// An unchanged draft handed back before registration can use its original ID.
// Editing the draft or its choices ends that association.
const returned = new WeakMap<ComposerDraft, { choices: NewAgentChoices; id: string }>();

/** Only the journal owns a start. The draft stays put until its write has
 * been verified and only the same, still empty editor can take it back. */
export async function startWorkNewTerminal(
	isRepo: boolean,
	pickFolder: () => void,
	report: (message?: string) => void,
	waiting?: QuickDispatchIntentV1,
): Promise<void> {
	const { choices, attempt } = useWorkNewStore.getState();
	const draft = currentDraft();
	if (
		!choices?.hostId ||
		choices.cloud ||
		choices.cloudIfPossible ||
		attempt ||
		draft.sending ||
		(!draft.body.trim() && !draft.files.length)
	)
		return;
	if (!choices.folderPath && !choices.projectId) return pickFolder();
	const state = useStore.getState();
	const host = state.sshHosts.find(({ id }) => id === choices.hostId);
	const folder = newAgentFolder(choices, state.projects);
	if (!host || !folder || folder.sshHostId !== host.id) return report(t("agents.quickDispatch.projectGone"));
	if (waiting) {
		if (!sameTerminalDestination(waiting, choices, isRepo)) return;
		if (!sameTerminalSettings(waiting, choices)) return report(t("work.new.terminalPinned"));
	}
	const reason = unsupported(choices);
	if (reason) return report(reason);

	report();
	changeDraft({ sending: true });
	let owned = currentDraft();
	const unchanged = () => useWorkNewStore.getState().choices === choices && currentDraft() === owned;
	const checkHost = () => {
		const now = useStore.getState().sshHosts.find(({ id }) => id === host.id);
		if (!sameSshHostOperationalIdentity(now, host)) throw new Error(t("agents.quickDispatch.targetChanged"));
	};
	try {
		checkSize(draft.body);
		const project = waiting
			? state.projects.find((one) => one.id === waiting.projectId)
			: await state.ensureProjectForPath(folder.path, host.id);
		if (!unchanged()) return;
		checkHost();
		if (
			project?.kind !== "ssh" ||
			project.sshHostId !== host.id ||
			(choices.projectId && project.id !== choices.projectId)
		)
			throw new Error(t("agents.quickDispatch.projectGone"));
		const remoteTarget = quickDispatchRemoteTarget(project, state.sshHosts);
		if (!remoteTarget || (waiting && !sameQuickDispatchRemoteTarget(waiting.remoteTarget, remoteTarget)))
			throw new Error(t("agents.quickDispatch.targetChanged"));
		const useWorktree = usesIsolatedWorktree(isRepo, chosenCheckout(choices), false);
		if (!waiting && useWorktree && !project.isRepo) throw new Error(t("agents.startFailure.notRepository"));
		const resolvedBaseSha =
			!waiting && useWorktree
				? await resolveBaseCommit(project, "HEAD").catch((cause: unknown) => {
						if (cause instanceof Error && cause.message === WORKTREE_BASE_INVALID)
							throw new Error(t("agents.quickDispatch.noCommit"));
						throw cause;
					})
				: undefined;
		if (!unchanged()) return;
		checkHost();
		const attachmentPaths = await saveTerminalFiles(draft.files, remoteTarget, waiting?.intentId);
		if (!unchanged()) return;
		checkHost();
		checkSize(buildQuickDispatchPrompt(draft.body, attachmentPaths));
		const typedName = choices.name?.trim() || null;
		const previous = returned.get(draft);
		const intent = await (waiting
			? reopenQuickDispatchIntent(waiting.intentId, undefined, {
					expected: waiting,
					promptText: draft.body,
					attachmentPaths,
					stillCurrent: unchanged,
				})
			: beginQuickDispatchIntent(
					{
						promptText: draft.body,
						attachmentPaths,
						projectId: project.id,
						remoteTarget,
						providerId: choices.provider,
						accountId: choices.accountId,
						model: choices.model,
						effort: choices.effort,
						permissionOverride: choices.permission === "inherit" ? undefined : choices.permission,
						typedName,
						resolvedBaseSha,
						useWorktree,
						runSetup: false,
					},
					previous?.choices === choices ? previous.id : undefined,
					undefined,
					unchanged,
				)
		).catch((cause: unknown) => {
			if (cause instanceof QuickDispatchIntentChanged) return;
			throw new Error(t("work.new.recoverySaveFailed"));
		});
		if (!intent) return;
		// An account may still need sign-in. Keep the editor visible while the
		// server checks it, including on the very first attempt.
		const keepUntilReply = Boolean(waiting || intent.accountId);
		if (keepUntilReply) rememberSignInFiles(intent, draft.files);
		if (!keepUntilReply && unchanged()) {
			changeDraft({ body: "", files: [] });
			owned = currentDraft();
		}
		const id = await runQuickDispatch(intent);
		if (!unchanged()) return;
		const entry = readQuickDispatchIntents().find((one) => one.intentId === intent.intentId);
		if (entry && waitingForServerSignIn(entry)) return;
		if (keepUntilReply) {
			changeDraft({ body: "", files: [] });
			owned = currentDraft();
		}
		if (id) return showAgent(id);
		const agentId = quickDispatchAgentId(intent.intentId);
		const registered = () => useStore.getState().agents.some((agent) => agent.id === agentId);
		if (registered()) {
			// Another window may have finished it during our turn.
			if (!entry) showAgent(agentId);
			return;
		}
		await takeFailedQuickDispatchIntent(
			intent.intentId,
			() => unchanged() && !registered(),
			(failure) => {
				changeDraft({ body: draft.body, files: draft.files, sending: false });
				returned.set(currentDraft(), { choices, id: intent.intentId });
				report(failure.message);
			},
		);
	} catch (cause) {
		if (unchanged()) report(describeExternalFileDropError(cause, t));
	} finally {
		if (currentDraft().sending) changeDraft({ sending: false });
	}
}
