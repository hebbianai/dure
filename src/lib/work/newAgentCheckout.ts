import { fallbackAgentSlug } from "@/lib/agents/quickDispatch/quickDispatchNaming";
import { pathBasename } from "@/lib/files/paths";
import { t } from "@/lib/i18n";
import { asRecord, isRecord, nonEmptyString } from "@/lib/payloadGuards";
import {
	resolveBaseCommit,
	WORKTREE_BASE_INVALID,
} from "@/lib/scm/worktrees/baseCommit";
import { defaultBranchName } from "@/lib/scm/worktrees/worktreePlan";
import type { Project } from "@/types";
import type { NewAgentChoices, StartNewAgentRequest } from "./newAgentDraft";

/** Where in its folder's repository a new agent works: a worktree of its own,
 * from the current commit or a branch's; the folder's own checkout; or a
 * worktree that is there already. */
export type NewAgentCheckout =
	| { kind: "new"; baseBranch?: string }
	| { kind: "own" }
	| { kind: "existing"; path: string; branch: string };

/** Each project's or picked folder's checkout, by `checkoutKey`. */
export type NewAgentCheckouts = Readonly<Record<string, NewAgentCheckout>>;

type Place = Pick<NewAgentChoices, "projectId" | "folderPath" | "hostId" | "checkouts">;

const NEW_WORKTREE: NewAgentCheckout = { kind: "new" };

function checkoutKey(place: Place): string {
	return place.projectId ?? `${place.hostId ?? ""}\n${place.folderPath ?? ""}`;
}

export function chosenCheckout(place: Place): NewAgentCheckout {
	return place.checkouts?.[checkoutKey(place)] ?? NEW_WORKTREE;
}

export function withCheckout(
	place: Place,
	checkout: NewAgentCheckout,
): Pick<NewAgentChoices, "checkouts"> {
	return { checkouts: { ...place.checkouts, [checkoutKey(place)]: checkout } };
}

/** The folder a new agent starts in. One picked by hand is no registered
 * project: on this computer Git is asked what it is, and on a server the
 * reading of its worktrees tells. */
export function newAgentFolder(
	{ projectId, folderPath, hostId }: Place,
	projects: readonly Project[],
): Project | undefined {
	const project = projects.find((project) => project.id === projectId);
	if (project || !folderPath) return project;
	return {
		id: `folder:${folderPath}`,
		name: pathBasename(folderPath),
		path: folderPath,
		...(hostId
			? { kind: "ssh", sshHostId: hostId, isRepo: true }
			: { kind: "local", isRepo: false }),
	};
}

/** The name an existing worktree goes by: its branch, or its folder's name
 * when it is on none. */
export function worktreeName({ path, branch }: { path: string; branch: string }): string {
	return branch && branch !== "(detached)" ? branch : pathBasename(path);
}

/** The start request's worktree. None leaves a new worktree from the current
 * commit, or a folder that is no repository, to the backend. */
export async function startWorktree(
	request: StartNewAgentRequest,
	folder: Project | undefined,
): Promise<Record<string, unknown> | undefined> {
	if (request.cloud) return { ...request.cloud };
	const checkout = chosenCheckout(request);
	if (!folder) return undefined;
	if (checkout.kind === "own") return { kind: "project_root" };
	if (checkout.kind === "existing")
		return { kind: "existing_checkout_path", path: checkout.path };
	const { baseBranch } = checkout;
	if (!baseBranch) return undefined;
	const commit = await resolveBaseCommit(folder, `refs/heads/${baseBranch}`).catch(
		(cause: unknown) => {
			if (cause instanceof Error && cause.message === WORKTREE_BASE_INVALID)
				throw new Error(t("work.new.baseUnreadable", { branch: baseBranch }));
			throw cause;
		},
	);
	// The backend names a branch only for a worktree it bases itself. This has
	// the same shape: the task's words and a part that is this start's alone.
	const name = fallbackAgentSlug(request.name?.trim() || request.body) ?? "agent";
	return {
		kind: "dedicated",
		branch: `${defaultBranchName(name)}-${request.requestId.slice(0, 8)}`,
		base_commit_sha: commit,
	};
}

/** Whether a kept start's checkouts can be read back. */
export function validCheckouts(value: unknown): value is NewAgentCheckouts | undefined {
	if (value === undefined) return true;
	return (
		isRecord(value) &&
		Object.values(value).every((item) => {
			const checkout = asRecord(item);
			if (checkout?.kind === "own") return true;
			if (checkout?.kind === "new")
				return checkout.baseBranch === undefined || nonEmptyString(checkout.baseBranch);
			return (
				checkout?.kind === "existing" &&
				nonEmptyString(checkout.path) &&
				typeof checkout.branch === "string"
			);
		})
	);
}
