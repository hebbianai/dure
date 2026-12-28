import { sameQuickDispatchRemoteTarget } from "@/lib/agents/quickDispatch/quickDispatchDefaults";
import {
	type QuickDispatchIntentV1,
	type QuickDispatchRemoteTarget,
	readQuickDispatchIntents,
	waitingForServerSignIn,
} from "@/lib/agents/quickDispatch/quickDispatchIntent";
import { mediaTypeForFileName } from "@/lib/files/externalFileDrop";
import { pathBasename } from "@/lib/files/paths";
import type { ComposerDraft } from "@/lib/team/composerDrafts";
import type { TeamDraftFile } from "@/lib/team/teamModel";
import { chosenCheckout, usesIsolatedWorktree } from "./newAgentCheckout";
import type { NewAgentChoices } from "./newAgentDraft";

/** The destination identifies the registered agent. Its settings are checked
 * separately so changing a model cannot accidentally start a second agent. */
export function sameTerminalDestination(
	intent: QuickDispatchIntentV1,
	choices: NewAgentChoices,
	isRepo: boolean,
): boolean {
	const target = intent.remoteTarget;
	const checkout = chosenCheckout(choices);
	return Boolean(
		target &&
			!choices.cloud &&
			!choices.cloudIfPossible &&
			target.hostId === choices.hostId &&
			(choices.projectId ? intent.projectId === choices.projectId : target.path === choices.folderPath) &&
			intent.providerId === choices.provider &&
			(intent.accountId ?? null) === choices.accountId &&
			checkout.kind !== "existing" &&
			!(checkout.kind === "new" && checkout.baseBranch) &&
			(intent.useWorktree !== false) === usesIsolatedWorktree(isRepo, checkout, false),
	);
}

export function sameTerminalSettings(intent: QuickDispatchIntentV1, choices: NewAgentChoices): boolean {
	return (
		intent.model === choices.model &&
		(intent.effort ?? null) === choices.effort &&
		(intent.permissionOverride ?? "inherit") === choices.permission &&
		intent.typedName === (choices.name?.trim() || null)
	);
}

// A file keeps its identity when its neighbours are removed or reordered.
// Never infer an uploaded path from a file name or from its position alone.
const uploaded = new WeakMap<
	TeamDraftFile,
	{ intentId: string; target: QuickDispatchRemoteTarget; path: string }
>();

export function rememberSignInFiles(intent: QuickDispatchIntentV1, files: readonly TeamDraftFile[]) {
	const target = intent.remoteTarget;
	if (!target) return;
	files.forEach((file, index) => {
		uploaded.set(file, { intentId: intent.intentId, target, path: intent.attachmentPaths[index] });
	});
}

export function uploadedPath(file: TeamDraftFile, target: QuickDispatchRemoteTarget, intentId?: string) {
	const saved = uploaded.get(file);
	if (!saved || (file.dataB64 !== undefined && saved.intentId !== intentId)) return;
	return sameQuickDispatchRemoteTarget(saved.target, target) ? saved.path : undefined;
}

/** An untouched copy of the request another window took up. */
export function showsSignInMessage(
	intent: QuickDispatchIntentV1,
	draft: Pick<ComposerDraft, "body" | "files">,
) {
	const target = intent.remoteTarget;
	return (
		target &&
		draft.body === intent.promptText &&
		draft.files.length === intent.attachmentPaths.length &&
		draft.files.every((file, i) => uploadedPath(file, target, intent.intentId) === intent.attachmentPaths[i])
	);
}

/** Rebuild the editor once on first opening New. Only server paths, never
 * file contents, are durable. A fresh choice or prefilled draft wins. */
export function signInDraft() {
	const intent = readQuickDispatchIntents().reverse().find(waitingForServerSignIn);
	if (!intent?.remoteTarget) return;
	const choices: NewAgentChoices = {
		hostId: intent.remoteTarget.hostId,
		projectId: intent.projectId,
		provider: intent.providerId,
		accountId: intent.accountId ?? null,
		accountChoice: "fixed",
		model: intent.model,
		effort: intent.effort ?? null,
		permission: intent.permissionOverride ?? "inherit",
		name: intent.typedName,
		reportsTo: null,
		checkouts: { [intent.projectId]: { kind: intent.useWorktree === false ? "own" : "new" } },
	};
	const files = intent.attachmentPaths.map((path) => {
		const fileName = pathBasename(path);
		return { fileName, mediaType: mediaTypeForFileName(fileName), bytes: 0 };
	});
	rememberSignInFiles(intent, files);
	return { choices, body: intent.promptText, files };
}
