import { gitExec } from "@/lib/scm/history/git";
import type { Project } from "@/types";

const GIT_OBJECT_ID = /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/;

/** The code of a base that names no commit in the project's repository. */
export const WORKTREE_BASE_INVALID = "agent_run_worktree_base_invalid";

/** The commit a new worktree starts from; no `baseRef` is the project's HEAD. */
export async function resolveBaseCommit(
	project: Project,
	baseRef: string | undefined,
): Promise<string> {
	const revision = `${baseRef ?? "HEAD"}^{commit}`;
	const result = await gitExec(project, ["rev-parse", "--verify", revision]);
	const commit = result.stdout.trim();
	if (result.code !== 0 || !GIT_OBJECT_ID.test(commit)) {
		throw new Error(WORKTREE_BASE_INVALID);
	}
	return commit;
}
