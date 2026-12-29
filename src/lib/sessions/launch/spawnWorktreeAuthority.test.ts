import { afterEach, expect, it, vi } from "vitest";
import { materializeWorktree } from "@/lib/sessions/launch/spawnWorktreeAuthority";
import type { Project } from "@/types";

const provisionWorktree = vi.hoisted(() => vi.fn());
vi.mock("@/lib/ipc/git", async (original) => ({ ...(await original<object>()), provisionWorktree }));
vi.mock("@/lib/ipc", async (original) => ({
	...(await original<object>()),
	listDir: vi.fn(async () => []),
	provisionWorktree,
}));

afterEach(() => vi.clearAllMocks());

const project = { id: "p", name: "app", path: "C:/work/app", kind: "local", isRepo: true } as Project;
const intent = {
	mode: "planned" as const,
	agentName: "area",
	path: "C:/work/app/.worktrees/area",
	branch: "agent/area",
};

it("knows the worktree it planned in the spelling Windows gives it back", async () => {
	const made = { path: "C:/work/app\\.worktrees\\area", branch: "agent/area" };
	provisionWorktree.mockResolvedValue(made);
	await expect(materializeWorktree(project, intent, undefined, true)).resolves.toEqual({
		worktree: made,
		created: true,
	});
});

it("refuses a worktree in another folder", async () => {
	provisionWorktree.mockResolvedValue({ path: "C:\\work\\other", branch: "agent/area" });
	await expect(materializeWorktree(project, intent, undefined, true)).rejects.toMatchObject({
		code: "worktree_identity_mismatch",
	});
});
