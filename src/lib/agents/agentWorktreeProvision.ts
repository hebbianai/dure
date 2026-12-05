// The desktop's one way to give an agent a worktree. A caller's plan (the
// branch picker), or the name-based plan when the caller names only the agent,
// runs through the backend's plan executor: locally, or as the same command on
// the project's SSH host. Dependencies are injectable so fixtures test it.
import { loadRepoBranchState } from "@/lib/agents/repoBranchLoad";
import * as ipc from "@/lib/ipc";
import type { WorktreeProvisionPlan } from "@/lib/ipc";
import { t } from "@/lib/i18n";
import {
	planNamedAgentWorktree,
	worktreePlanRefusal,
} from "@/lib/scm/worktrees/worktreePlan";
import type { Project, SshHostConfig } from "@/types";

export type AgentWorktreeProvisionDeps = Pick<
	typeof ipc,
	"provisionWorktree" | "provisionWorktreeCommand" | "sshExecOnce"
> & { loadRepoBranchState: typeof loadRepoBranchState };

export interface ProvisionedAgentWorktree {
	readonly path: string;
	readonly branch: string;
}

/** The part of a plan the executor reads; the backend derives the rest. */
type AgentWorktreePlan = Omit<WorktreeProvisionPlan, "repo">;

// Read `@/lib/ipc` at call time: tests that mock it with only a few exports
// still import this module.
const desktopDeps: AgentWorktreeProvisionDeps = {
	provisionWorktree: (plan) => ipc.provisionWorktree(plan),
	provisionWorktreeCommand: (plan) => ipc.provisionWorktreeCommand(plan),
	sshExecOnce: (...args) => ipc.sshExecOnce(...args),
	loadRepoBranchState: (...args) => loadRepoBranchState(...args),
};

export async function provisionAgentWorktree(
	input: {
		project: Project;
		name: string;
		useWorktree: boolean;
		worktreePlan?: AgentWorktreePlan;
		/** Where a name-based branch starts (a fork's source branch). */
		baseRef?: string;
		/** A durable outer saga already provisioned this exact worktree. */
		provisionedWorktree?: ProvisionedAgentWorktree;
		sshHosts: readonly SshHostConfig[];
	},
	io: AgentWorktreeProvisionDeps = desktopDeps,
): Promise<ProvisionedAgentWorktree> {
	const { project, provisionedWorktree, sshHosts } = input;
	if (provisionedWorktree) return provisionedWorktree;
	if (!(input.useWorktree && project.isRepo)) {
		return { path: project.path, branch: "" };
	}
	const host =
		project.kind === "ssh"
			? sshHosts.find((h) => h.id === project.sshHostId)
			: undefined;
	if (project.kind === "ssh" && !host) {
		throw new Error(t("common.sshHostNotFound"));
	}
	const plan =
		input.worktreePlan ??
		(await namedAgentWorktreePlan(
			project,
			input.name,
			input.baseRef,
			sshHosts,
			io,
		));
	const req: WorktreeProvisionPlan = {
		repo: project.path,
		branch: plan.branch,
		worktreePath: plan.worktreePath,
		action: plan.action,
		baseRef: plan.baseRef,
		// 전체 경로가 아니라 루트만 보낸다 — 조립은 백엔드가 한다(경로 바꿔치기
		// 방지). 이걸 빼면 백엔드가 .worktrees/를 기본으로 되돌려 고급의
		// '워크트리 위치' 선택이 조용히 무시된다.
		worktreeRoot: plan.worktreeRoot,
	};
	if (!host) {
		const wt = await io.provisionWorktree(req);
		return { path: wt.path, branch: wt.branch };
	}
	const [cmd, path] = await io.provisionWorktreeCommand(req);
	const r = await io.sshExecOnce(ipc.hostToOpts(host), cmd);
	if (r.code !== 0) {
		// adopt 검증(grep -qxF)은 조용히 실패한다 — 빈 출력이면 설명 메시지로.
		const detail = (r.stdout + r.stderr).trim();
		throw new Error(detail || t("agents.worktree.remoteProvisionFailed"));
	}
	// 실제 브랜치는 stdout 트레일러(git add 진행은 stderr) — 없으면 계획값 폴백.
	return {
		path,
		branch:
			r.stdout.match(/^worktree-branch (.+)$/m)?.[1]?.trim() ?? plan.branch,
	};
}

/** Plans `agent/<name>` against the repository as it is now. */
async function namedAgentWorktreePlan(
	project: Project,
	agentName: string,
	baseRef: string | undefined,
	sshHosts: readonly SshHostConfig[],
	io: AgentWorktreeProvisionDeps,
): Promise<AgentWorktreePlan> {
	const repo = await io.loadRepoBranchState(project, sshHosts);
	const plan = planNamedAgentWorktree({
		repoPath: project.path,
		agentName,
		baseRef,
		branches: repo.branches,
		worktrees: repo.worktrees,
	});
	const refusal = worktreePlanRefusal(plan);
	if (refusal) throw new Error(refusal);
	return plan;
}
