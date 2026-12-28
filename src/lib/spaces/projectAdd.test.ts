import { beforeEach, describe, expect, it, vi } from "vitest";

const gitStatusMock = vi.fn();
const gitExecLocalMock = vi.fn();
const trustProjectMock = vi.fn();
const inspectDirectoryMock = vi.fn();

vi.mock("@/lib/ipc", () => ({
	gitStatus: (path: string) => gitStatusMock(path),
	gitExecLocal: (path: string, args: string[]) => gitExecLocalMock(path, args),
	trustProjectFolder: (path: string) => trustProjectMock(path),
	inspectLocalDirectory: (path: string) => inspectDirectoryMock(path),
}));

import {
	createLocalProject,
	inspectLocalProject,
	projectNameForPath,
	applyProjectRepositoryObservation,
	planProjectRegistration,
	repositoryOriginFacts,
	withRepositoryKey,
} from "@/lib/spaces/projectAdd";
import type { Project } from "@/types";

describe("repository observation", () => {
	const snapshot: Project = { id: "repo", name: "Original", path: "/repo", kind: "local", isRepo: false };
	it("preserves a concurrent rename and only updates the observed repository flag", () => {
		expect(applyProjectRepositoryObservation([{ ...snapshot, name: "Renamed" }], snapshot, true))
			.toEqual([{ ...snapshot, name: "Renamed", isRepo: true }]);
	});
	it("does not resurrect a removed project, redirect a moved one, or replace a newer observation", () => {
		expect(applyProjectRepositoryObservation([], snapshot, true)).toEqual([]);
		const moved = { ...snapshot, path: "/moved" };
		expect(applyProjectRepositoryObservation([moved], snapshot, true)).toEqual([moved]);
		const newer = { ...snapshot, isRepo: true };
		expect(applyProjectRepositoryObservation([newer], snapshot, false)).toEqual([newer]);
	});
});

describe("repository key", () => {
	const KEY = "git.example.com/owner/app";
	const unkeyed: Project = { id: "repo", name: "app", path: "/repo", kind: "ssh", sshHostId: "h", isRepo: true };
	const keyed: Project = { ...unkeyed, repositoryKey: KEY };

	it("says nothing of the key when the origin could not be read", () => {
		expect(repositoryOriginFacts("/a/app", undefined)).toEqual({ name: "app" });
		expect(repositoryOriginFacts("/a/app", null).repositoryKey).toBeNull();
		expect(
			repositoryOriginFacts("/a/app", "https://user:pw@git.example.com/owner/app.git"),
		).toEqual({ name: "app", repositoryKey: KEY });
	});

	it("takes, changes and drops a key, and leaves the record alone otherwise", () => {
		expect(withRepositoryKey(unkeyed, KEY)).toEqual(keyed);
		expect(withRepositoryKey(keyed, null)).toEqual(unkeyed);
		expect(withRepositoryKey(keyed, KEY)).toBe(keyed);
		expect(withRepositoryKey(keyed, undefined)).toBe(keyed);
		expect(withRepositoryKey(unkeyed, null)).toBe(unkeyed);
	});

	it("gives an older record its key when the same folder is added again", () => {
		const { projects, project } = planProjectRegistration([unkeyed], {
			...keyed,
			id: "again",
		});
		expect(project).toEqual(keyed);
		expect(projects).toEqual([keyed]);
	});
});

beforeEach(() => {
	vi.clearAllMocks();
	gitStatusMock.mockResolvedValue({ isRepo: true });
	gitExecLocalMock.mockResolvedValue({
		stdout: "",
		stderr: "",
		code: 1,
	});
	trustProjectMock.mockResolvedValue(true);
	inspectDirectoryMock.mockImplementation(async (path: string) => path);
});

it("finds a Windows project however its folder is spelled", () => {
	const added: Project = { id: "app", name: "app", path: "C:/Work/App", kind: "local", isRepo: true };
	for (const path of ["C:\\Work\\App", "\\\\?\\C:\\Work\\App", "c:\\work\\app\\"]) {
		const { projects, project } = planProjectRegistration([added], { ...added, id: "again", path });
		expect(projects).toEqual([added]);
		expect(project).toBe(added);
	}
	expect(planProjectRegistration([added], { ...added, id: "other", path: "C:\\Work\\App2" }).projects).toHaveLength(2);
});

describe("projectNameForPath", () => {
	it("마지막 경로 이름을 쓴다", () => {
		expect(projectNameForPath("/a/b/HebbianIDE")).toBe("HebbianIDE");
	});

	it("후행 슬래시가 있어도 같다", () => {
		expect(projectNameForPath("/a/b/HebbianIDE/")).toBe("HebbianIDE");
	});

	it("이름을 뽑을 수 없으면 경로 그대로", () => {
		expect(projectNameForPath("/")).toBe("/");
	});
});

describe("inspectLocalProject", () => {
	it("does not mistake an absent folder for a valid non-Git location", async () => {
		gitStatusMock.mockResolvedValue({ isRepo: false });
		inspectDirectoryMock.mockRejectedValue(
			new Error("/missing: No such file or directory"),
		);
		await expect(createLocalProject("/missing")).rejects.toThrow(
			"No such file or directory",
		);
		expect(trustProjectMock).not.toHaveBeenCalled();
		expect(gitStatusMock).not.toHaveBeenCalled();
	});
	it("does not trust a folder during inspection", async () => {
		await inspectLocalProject("/Users/jwan");
		expect(trustProjectMock).not.toHaveBeenCalled();
	});
});

describe("createLocalProject", () => {
	it("uses the origin repository name instead of the checkout directory name", async () => {
		gitExecLocalMock.mockImplementation((_path: string, args: string[]) => {
			if (args[0] === "worktree") {
				return Promise.resolve({
					stdout:
						"worktree /a/b/HebbianIDE\0HEAD abc\0branch refs/heads/main\0\0",
					stderr: "",
					code: 0,
				});
			}
			return Promise.resolve({
				stdout: "https://github.com/hebbianai/dure-internal.git\n",
				stderr: "",
				code: 0,
			});
		});

		const project = await createLocalProject("/a/b/HebbianIDE");

		expect(project.name).toBe("dure-internal");
		expect(project.repositoryKey).toBe("github.com/hebbianai/dure-internal");
	});

	it("linked worktree를 공통 저장소의 primary Project로 정규화한다", async () => {
		gitExecLocalMock.mockResolvedValue({
			stdout:
				"worktree /a/b/HebbianIDE\0HEAD abc\0branch refs/heads/main\0\0worktree /a/b/HebbianIDE/.worktrees/patric\0HEAD def\0branch refs/heads/patric\0\0",
			stderr: "",
			code: 0,
		});
		const project = await createLocalProject(
			"/a/b/HebbianIDE/.worktrees/patric",
		);

		expect(project).toMatchObject({
			name: "HebbianIDE",
			path: "/a/b/HebbianIDE",
			kind: "local",
			isRepo: true,
		});
		expect(gitExecLocalMock).toHaveBeenCalledWith(
			"/a/b/HebbianIDE/.worktrees/patric",
			["worktree", "list", "--porcelain", "-z"],
		);
		// What was picked, not what Git reports there.
		expect(trustProjectMock.mock.calls).toEqual([["/a/b/HebbianIDE/.worktrees/patric"]]);
	});

	it("추가한 경로만 Codex 신뢰에 넣는다 — 넓히지 않는다", async () => {
		await createLocalProject("/a/b/proj");
		expect(trustProjectMock).toHaveBeenCalledTimes(1);
		expect(trustProjectMock).toHaveBeenCalledWith("/a/b/proj");
	});

	it("git 상태를 프로젝트에 반영한다", async () => {
		gitStatusMock.mockResolvedValue({ isRepo: false });
		const project = await createLocalProject("/a/b/proj");
		expect(project).toMatchObject({
			name: "proj",
			path: "/a/b/proj",
			kind: "local",
			isRepo: false,
		});
		expect(project.id).toMatch(/^proj-/);
	});

	// 신뢰 등록이 실패해도 결과는 "modal이 뜬다"일 뿐이다 — 그것 때문에
	// 프로젝트를 못 여는 게 더 나쁘다.
	it("신뢰 등록이 실패해도 프로젝트 추가를 막지 않는다", async () => {
		trustProjectMock.mockRejectedValue(new Error("no codex home"));
		await expect(createLocalProject("/a/b/proj")).resolves.toMatchObject({
			path: "/a/b/proj",
		});
	});

	it("waits for the canonical trust attempt before returning", async () => {
		let resolveTrust!: (value: boolean) => void;
		let markTrustStarted!: () => void;
		const trustStarted = new Promise<void>((resolve) => {
			markTrustStarted = resolve;
		});
		trustProjectMock.mockImplementationOnce(
			() =>
				new Promise<boolean>((resolve) => {
					resolveTrust = resolve;
					markTrustStarted();
				}),
		);

		let settled = false;
		const creation = createLocalProject("/a/b/proj").finally(() => {
			settled = true;
		});
		await trustStarted;
		await Promise.resolve();
		expect(settled).toBe(false);

		resolveTrust(true);
		await expect(creation).resolves.toMatchObject({ path: "/a/b/proj" });
	});

	it("registers a validated folder when Git information is unavailable", async () => {
		gitExecLocalMock.mockRejectedValue(new Error("Git unavailable"));
		gitStatusMock.mockRejectedValue(new Error("Git metadata is unreadable"));
		await expect(createLocalProject("/a/b/proj")).resolves.toMatchObject({
			name: "proj",
			path: "/a/b/proj",
			kind: "local",
			isRepo: false,
		});
		expect(inspectDirectoryMock).toHaveBeenCalledWith("/a/b/proj");
		expect(trustProjectMock).toHaveBeenCalledWith("/a/b/proj");
	});

	it("uses the inspected canonical folder when Git cannot normalize an alias", async () => {
		inspectDirectoryMock.mockResolvedValue("/private/tmp/workspace");
		gitExecLocalMock.mockRejectedValue(new Error("Git unavailable"));
		gitStatusMock.mockResolvedValue({ isRepo: false });
		await expect(createLocalProject("/tmp/workspace")).resolves.toMatchObject({
			path: "/private/tmp/workspace",
			name: "workspace",
			isRepo: false,
		});
		expect(gitStatusMock).toHaveBeenCalledWith("/private/tmp/workspace");
		expect(trustProjectMock).toHaveBeenCalledWith("/private/tmp/workspace");
	});
});
