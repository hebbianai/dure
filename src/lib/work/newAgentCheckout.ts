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
import { normalizeWorktreePath } from "./workSideTeam";
import type {
	NewAgentCheckout,
	NewAgentCheckouts,
	NewAgentChoices,
	StartNewAgentRequest,
} from "./newAgentDraft";

type Place = Pick<NewAgentChoices, "projectId" | "folderPath" | "folderIsRepo" | "hostId" | "checkouts">;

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
 * project; its picker saw whether it is a repository. */
export function newAgentFolder(
	{ projectId, folderPath, folderIsRepo, hostId }: Place,
	projects: readonly Project[],
): Project | undefined {
	const project = projects.find((project) => project.id === projectId);
	if (project || !folderPath) return project;
	return {
		id: `folder:${folderPath}`,
		name: pathBasename(folderPath),
		path: folderPath,
		...(hostId
			? { kind: "ssh" as const, sshHostId: hostId }
			: { kind: "local" as const }),
		isRepo: folderIsRepo === true,
	};
}

/** The name an existing worktree goes by: its branch, or its folder's name
 * when it is on none. */
export function worktreeName({ path, branch }: { path: string; branch: string }): string {
	return branch && branch !== "(detached)" ? branch : pathBasename(path);
}

/** What the run line says of a checkout; nothing for the usual one, a new
 * worktree from the current commit. */
export function checkoutLine(checkout: NewAgentCheckout): string | undefined {
	if (checkout.kind === "own") return t("work.new.inOwnCheckout");
	if (checkout.kind === "existing")
		return t("work.new.inWorktree", { name: worktreeName(checkout) });
	return checkout.baseBranch && t("work.new.fromBranch", { branch: checkout.baseBranch });
}

/** Whether a Git repository selection will launch in a fresh isolated worktree. */
export function usesIsolatedWorktree(
	isRepo: boolean,
	checkout: NewAgentCheckout | undefined,
	cloud: boolean,
): boolean {
	return !cloud && isRepo && checkout?.kind === "new";
}

/** Returns the worktree path when a started agent works in a separate copy
 * distinct from its project or launch place; undefined for own-checkout,
 * no-project, and cloud starts. */
export function separateStartedWorktreePath({
	place,
	worktreePath,
	agentWorktreePath,
	cloud,
}: {
	place: string;
	worktreePath?: string;
	agentWorktreePath?: string;
	cloud?: boolean;
}): string | undefined {
	if (cloud) return undefined;
	const candidate = worktreePath?.trim() || agentWorktreePath?.trim();
	if (!candidate) return undefined;
	return normalizeWorktreePath(candidate) !== normalizeWorktreePath(place)
		? candidate
		: undefined;
}

/** Work's rows of the agents that already work in a folder. One this app
 * can't reach may still be at work there. */
export function agentsWorkingIn<
	Row extends {
		agent?: {
			profile: string;
			session: "live" | "unreached" | "ended";
			app: { worktreePath: string };
		};
	},
>(path: string, rows: readonly Row[], profile: string | undefined): Row[] {
	const folder = normalizeWorktreePath(path);
	return rows.filter(
		({ agent }) =>
			agent !== undefined &&
			agent.profile === profile &&
			agent.session !== "ended" &&
			normalizeWorktreePath(agent.app.worktreePath) === folder,
	);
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
