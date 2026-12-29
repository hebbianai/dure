import { describe, expect, it, vi } from "vitest";
import { resolveRunPresentationProject } from "@/lib/agents/runPresentationProject";
import { structuredRunPresentationDependencies } from "@/lib/agents/structuredRunPresentation";
import { cliManagedRunPresentationDependencies } from "@/lib/cli/cliManagedRunPresentation";
import { backgroundManagedRunPresentationDependencies } from "@/lib/cli/managedRunBackgroundPresentation";
import { useStore } from "@/store";
import type { Project } from "@/types";

const project: Project = {
	id: "client-project",
	name: "HebbianIDE",
	path: "/workspace/HebbianIDE",
	kind: "local",
	isRepo: true,
};

function fail(code: string, message: string): never {
	throw Object.assign(new Error(message), { code });
}

describe("Run presentation project resolution", () => {
	it("maps an opaque backend project ID through the canonical root", async () => {
		const ensureProject = vi.fn(async () => project);

		await expect(
			resolveRunPresentationProject(
				[project],
				`${project.path}/`,
				undefined,
				ensureProject,
				fail,
			),
		).resolves.toBe(project);
		expect(ensureProject).toHaveBeenCalledWith(`${project.path}/`, undefined);
	});

	it("fails typed before mutation when one root has duplicate projections", async () => {
		const ensureProject = vi.fn(async () => project);
		const duplicate = { ...project, id: "client-project-copy" };

		await expect(
			resolveRunPresentationProject(
				[project, duplicate],
				project.path,
				undefined,
				ensureProject,
				fail,
			),
		).rejects.toMatchObject({ code: "client_project_ambiguous" });
		expect(ensureProject).not.toHaveBeenCalled();
	});

	it("matches Windows project roots across slash, case, and extended-length spellings (#5195)", async () => {
		const win: Project = { ...project, id: "win-1", path: "C:\\Users\\Dev\\Repo" };
		const dup: Project = { ...project, id: "win-2", path: "c:/users/dev/repo/" };
		const ensureProject = vi.fn(async () => win);

		await expect(
			resolveRunPresentationProject([win], "\\\\?\\C:\\Users\\Dev\\Repo\\", undefined, ensureProject, fail),
		).resolves.toBe(win);
		await expect(
			resolveRunPresentationProject([win, dup], "C:\\Users\\Dev\\Repo", undefined, ensureProject, fail),
		).rejects.toMatchObject({ code: "client_project_ambiguous" });
	});
});

it("every view of a Run registers its project the same way, and as no person's choice", async () => {
	const ensureProjectForPath = vi.fn(async () => project);
	const addLocalProject = vi.fn();
	const before = useStore.getState();
	useStore.setState({ ensureProjectForPath, addLocalProject });
	try {
		for (const { ensureProject } of [
			backgroundManagedRunPresentationDependencies,
			cliManagedRunPresentationDependencies,
			structuredRunPresentationDependencies,
		]) {
			await ensureProject("/repo/run", "host");
		}
	} finally {
		useStore.setState({
			ensureProjectForPath: before.ensureProjectForPath,
			addLocalProject: before.addLocalProject,
		});
	}
	expect(ensureProjectForPath.mock.calls).toEqual(
		Array(3).fill(["/repo/run", "host"]),
	);
	expect(addLocalProject).not.toHaveBeenCalled();
});
