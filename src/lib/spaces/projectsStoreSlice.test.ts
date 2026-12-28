import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Project, SshHostConfig } from "@/types";

import { setDesktopPlatform } from "@/test/desktopPlatform";
const windows = vi.hoisted(() => ({
	register: vi.fn(),
	answer: vi.fn(),
	current: vi.fn(),
}));
vi.mock("@tauri-apps/api/webviewWindow", () => ({ getCurrentWebviewWindow: windows.current }));
vi.mock("@/lib/ipc/dureBackend", () => ({
	resolveSelectedDureBackendRouteAuthority: async () => ({ profileId: "local", target: { source: "local" } }),
	createDureBackendRequester: () => windows.register,
	answerSharedProject: windows.answer,
}));

const remoteProjectDirectoryMock = vi.hoisted(() => vi.fn());
const trustProjectFolderMock = vi.hoisted(() => vi.fn(async (_path: string) => true));

const backendMock = vi.hoisted(() => vi.fn());
const trustServerProjectsMock = vi.hoisted(() => vi.fn());
vi.mock("@/lib/ipc/dureBackendProfiles", () => ({
	resolveSshHostDureBackendRouteAuthority: backendMock,
}));
const serverTrustMock = vi.hoisted(() => vi.fn());
vi.mock("@/lib/ipc/dureFolderQuestions", () => ({
	trustServerProjects: trustServerProjectsMock,
	readServerProjectTrust: serverTrustMock,
}));
vi.mock("@/lib/ipc/telemetry", () => ({ track: vi.fn() }));
vi.mock("@/lib/ipc", () => ({
	hostToOpts: vi.fn(() => ({ target: "host" })),
	parseWorktreeScan: vi.fn(),
	scanWorktrees: vi.fn(),
	scanWorktreesCommand: vi.fn(),
	sshExecOnce: vi.fn(),
	remoteProjectDirectory: remoteProjectDirectoryMock,
	trustProjectFolder: trustProjectFolderMock,
	gitExecLocal: vi.fn(async () => ({ stdout: "", stderr: "", code: 1 })),
	gitStatus: vi.fn(async () => ({ isRepo: true })),
	inspectLocalDirectory: vi.fn(async (path: string) => path),
}));

import { track } from "@/lib/ipc/telemetry";
import { applyProjectRepositoryObservation, planProjectRegistration } from "./projectAdd";
import { createProjectsStoreSlice } from "./projectsStoreSlice";

beforeEach(() => {
	vi.clearAllMocks();
});

/** Minimal host harness — applies updater patches the way Zustand's set does. */
function harness() {
	const slice = createProjectsStoreSlice(
		(updater) => {
			const next = updater(host.state);
			if (next === host.state) return;
			host.state = { ...host.state, ...next };
		},
		() => host.state,
		async (candidate) => {
			const registration = planProjectRegistration(
				host.state.projects,
				candidate,
			);
			host.state = { ...host.state, projects: registration.projects };
			return registration.project;
		},
		async (project, isRepo) => {
			host.state.projects = applyProjectRepositoryObservation(host.state.projects, project, isRepo);
		},
	);
	const host = {
		state: {
			...slice,
			sshHosts: [] as SshHostConfig[],
		} as ReturnType<typeof createProjectsStoreSlice> & {
			sshHosts: SshHostConfig[];
		},
	};
	return host;
}

const project = (id: string): Project => ({
	id,
	name: id,
	path: `/repo/${id}`,
	kind: "local",
	isRepo: true,
});

describe("projectsStoreSlice", () => {
	it("names a newly registered SSH repository from its origin", async () => {
		const host = harness();
		host.state.sshHosts = [
			{
				id: "host-one",
				name: "one",
				host: "one.example.com",
				port: 22,
				user: "dev",
				auth: "auto",
			},
		];
		remoteProjectDirectoryMock.mockResolvedValue({
			path: "C:/Users/dev/HebbianIDE",
			isRepo: true,
			origin: "https://dev:secret@github.com/hebbianai/dure-internal.git",
		});

		const project = await host.state.addRemoteProject(
			"host-one",
			"C:\\Users\\dev\\HebbianIDE",
		);

		expect(project.name).toBe("dure-internal");
		expect(project.path).toBe("C:/Users/dev/HebbianIDE");
		expect(project.isRepo).toBe(true);
		expect(project.repositoryKey).toBe("github.com/hebbianai/dure-internal");
		expect(host.state.projects).toEqual([project]);
		// The address can hold a password or token: none of it is kept.
		expect(JSON.stringify(project)).not.toContain("secret");
	});

	it("offers project_added once per project the store did not know", async () => {
		const host = harness();
		host.state.sshHosts = [
			{
				id: "host-one",
				name: "one",
				host: "one.example.com",
				port: 22,
				user: "dev",
				auth: "auto",
			},
		];
		remoteProjectDirectoryMock.mockResolvedValue({
			path: "/srv/repo",
			isRepo: true,
			origin: null,
		});
		await host.state.addRemoteProject("host-one", "/srv/repo");
		await host.state.addRemoteProject("host-one", "/srv/repo");
		expect(host.state.projects).toHaveLength(1);
		expect(vi.mocked(track).mock.calls).toEqual([
			["project_added", { kind: "ssh" }],
		]);
	});

	it("toggleProjectPin은 켜고 끄기를 반복한다", () => {
		const host = harness();
		host.state.toggleProjectPin("p1");
		expect(host.state.pinnedProjects).toEqual(["p1"]);
		host.state.toggleProjectPin("p1");
		expect(host.state.pinnedProjects).toEqual([]);
	});

	it("ensureProjectForPath는 같은 경로의 기존 프로젝트를 재사용한다", async () => {
		const host = harness();
		const existing = project("p1");
		host.state.projects = [existing];
		const resolved = await host.state.ensureProjectForPath(existing.path);
		expect(resolved).toBe(existing);
		expect(host.state.projects).toHaveLength(1);
	});
});

it("registers a Run's project like any other, and leaves trust to the person who adds a folder", async () => {
	const host = harness();
	const registered = await host.state.ensureProjectForPath("/repo/run");
	expect(registered).toMatchObject({
		path: "/repo/run",
		name: "run",
		kind: "local",
		isRepo: true,
	});
	expect(host.state.projects).toEqual([registered]);
	expect(track).toHaveBeenCalledWith("project_added", { kind: "local" });
		expect(await host.state.registerLocalProject("/repo/run")).toBe(registered);
	expect(trustProjectFolderMock).not.toHaveBeenCalled();

	// Working in a folder is no choice of it, listed or not; adding it is.
	expect(await host.state.ensureProjectForPath("/repo/run")).toBe(registered);
	await host.state.ensureProjectForPath("/repo/other");
	expect(trustProjectFolderMock).not.toHaveBeenCalled();
	expect(await host.state.addLocalProject("/repo/run")).toBe(registered);
	expect(trustProjectFolderMock.mock.calls).toEqual([["/repo/run"]]);
	expect(host.state.projects).toHaveLength(2);
});

it("reuses the canonical remote folder when Windows input spelling differs", async () => {
	const host = harness();
	host.state.sshHosts = [
		{
			id: "remote",
			name: "remote",
			host: "remote.test",
			user: "dev",
			port: 22,
			auth: "auto",
		},
	];
	const existing: Project = {
		id: "existing",
		name: "work",
		path: "C:/Users/dev/work",
		kind: "ssh",
		sshHostId: "remote",
		isRepo: true,
	};
	host.state.projects = [existing];
	remoteProjectDirectoryMock.mockResolvedValue({
		path: existing.path,
		isRepo: true,
		origin: null,
	});
	expect(
		await host.state.ensureProjectForPath("C:\\Users\\dev\\work", "remote"),
	).toBe(existing);
	expect(host.state.projects).toEqual([existing]);
});

it("does not register a folder when its remote inspection fails", async () => {
	const host = harness();
	host.state.sshHosts = [
		{
			id: "remote",
			name: "remote",
			host: "remote.test",
			user: "dev",
			port: 22,
			auth: "auto",
		},
	];
	remoteProjectDirectoryMock.mockRejectedValue(
		new Error("directory was removed"),
	);
	await expect(
		host.state.addRemoteProject("remote", "C:/gone"),
	).rejects.toThrow("directory was removed");
	expect(host.state.projects).toEqual([]);
});

it("trusts a folder the person adds on a server there, and no folder an agent works in (#4448)", async () => {
	const host = harness();
	host.state.sshHosts = [
		{ id: "box", name: "box", host: "box.example.com", port: 22, user: "dev", auth: "auto" },
	];
	remoteProjectDirectoryMock.mockResolvedValue({ path: "/srv/repo", isRepo: true, origin: null });
	backendMock.mockResolvedValue({ profileId: "box-backend" });
	const registered = await host.state.addRemoteProject("box", "/srv/repo");
	expect(await host.state.ensureProjectForPath("/srv/repo", "box")).toBe(registered);
	expect(trustServerProjectsMock).not.toHaveBeenCalled();

	// Listed already or not, adding it is the person's choice.
	const trusted = { project: registered, untrusted: null };
	expect(await host.state.addServerProject("box", "/srv/repo")).toEqual(trusted);
	expect(trustServerProjectsMock.mock.calls).toEqual([["box-backend", ["/srv/repo"]]]);

	// The project stays where the answer isn't taken, and it is said why.
	const logged = vi.spyOn(console, "error").mockImplementation(() => undefined);
	serverTrustMock.mockResolvedValue({ asked: new Map([["/srv/repo", "/srv/repo"]]), trusted: [] });
	for (const [code, reason] of [
		["folder_trust_other_app", "other_app"],
		["folder_trust_folder_shared", "shared_folder"],
		["folder_trust_home_folder", "home_folder"],
		["backend_scope_mismatch", "unconfirmed_server"],
		["server_id_shared", "unconfirmed_server"],
		["backend_transport_capability_missing", "older_server"],
		["backend_transport_host_key_not_pinned", "no_host_key"],
		["full_window_required", "other_window"],
		["folder_trust_answer_expired", "late_answer"],
		["backend_transport_timeout", "failed"],
	]) {
		trustServerProjectsMock.mockRejectedValueOnce({ code, message: "refused" });
		expect(await host.state.addServerProject("box", "/srv/repo")).toEqual({
			project: registered,
			untrusted: { reason, profileId: "box-backend" },
		});
	}
	// Also where the server can't say what it has on record. Where every provider
	// there trusts the folder already, there is nothing to say.
	const refusal = { code: "folder_trust_other_app", message: "refused" };
	trustServerProjectsMock.mockRejectedValueOnce(refusal);
	serverTrustMock.mockRejectedValueOnce(new Error("out of reach"));
	expect((await host.state.addServerProject("box", "/srv/repo")).untrusted?.reason).toBe("other_app");
	trustServerProjectsMock.mockRejectedValueOnce(refusal);
	serverTrustMock.mockResolvedValue({ asked: new Map(), trusted: ["/srv/repo"] });
	expect(await host.state.addServerProject("box", "/srv/repo")).toEqual(trusted);
	logged.mockRestore();

	// A server without a Dure backend holds no start back.
	trustServerProjectsMock.mockClear();
	backendMock.mockResolvedValue(undefined);
	expect(await host.state.addServerProject("box", "/srv/repo")).toEqual(trusted);
	expect(trustServerProjectsMock).not.toHaveBeenCalled();
});

describe("adding a shared Windows project", () => {
	const path = "D:\\work\\app";
	const refusal = { code: "backend_project_root_writable_by_others", details: { sharedProjectId: "volume:file" } };

	beforeEach(() => {
		setDesktopPlatform("windows");
		windows.current.mockReturnValue({ label: "main" });
		windows.register.mockReset().mockResolvedValue({});
	});

	it.each([true, false])("asks once before saving or trusting the folder, allow=%s", async (allow) => {
		const host = harness();
		windows.register.mockRejectedValueOnce(refusal);
		const added = host.state.addLocalProject(path);
		await vi.waitFor(() => expect(host.state.sharedProjectQuestion?.path).toBe(path));
		expect(host.state.projects).toHaveLength(0);
		expect(trustProjectFolderMock).not.toHaveBeenCalled();
		host.state.sharedProjectQuestion!.answer(allow);
		if (allow) {
			await expect(added).resolves.toMatchObject({ path });
			expect(windows.register).toHaveBeenCalledTimes(2);
			expect(windows.register.mock.calls[1]).toEqual(windows.register.mock.calls[0]);
			await host.state.addLocalProject(path);
			expect(host.state.projects).toHaveLength(1);
		} else {
			await expect(added).rejects.toMatchObject({ name: "ChooseAnotherFolder" });
			expect(windows.register).toHaveBeenCalledTimes(1);
			expect(host.state.projects).toHaveLength(0);
			expect(trustProjectFolderMock).not.toHaveBeenCalled();
		}
		expect(windows.answer.mock.calls).toEqual([[path, "volume:file", allow]]);
		expect(host.state.sharedProjectQuestion).toBeNull();
	});

	it("never offers a different folder reported by Git for the chosen one", async () => {
		const { gitExecLocal } = await import("@/lib/ipc");
		vi.mocked(gitExecLocal).mockResolvedValueOnce({
			stdout: "worktree D:/somewhere/else\0", stderr: "", code: 0,
		});
		windows.register.mockRejectedValueOnce(refusal);
		const host = harness();
		const added = host.state.addLocalProject(path);
		await expect(added).rejects.toBe(refusal);
		await vi.waitFor(() => expect(windows.register).toHaveBeenCalled());
		expect(host.state.sharedProjectQuestion).toBeNull();
	});

	it.each([true, false])("asks about a folder chosen for a new agent and adds nothing, allow=%s", async (allow) => {
		const host = harness();
		windows.register.mockRejectedValueOnce(refusal);
		const chosen = host.state.inspectChosenFolder(path);
		await vi.waitFor(() => expect(host.state.sharedProjectQuestion?.path).toBe(path));
		host.state.sharedProjectQuestion!.answer(allow);
		if (allow) await expect(chosen).resolves.toMatchObject({ path });
		else await expect(chosen).rejects.toMatchObject({ name: "ChooseAnotherFolder" });
		expect(windows.answer).toHaveBeenLastCalledWith(path, "volume:file", allow);
		expect(host.state.projects).toHaveLength(0);
		expect(trustProjectFolderMock).not.toHaveBeenCalled();
	});

	it("names the repository when the chosen folder lies in it", async () => {
		const { gitExecLocal } = await import("@/lib/ipc");
		vi.mocked(gitExecLocal).mockResolvedValueOnce({
			stdout: "worktree d:/work/app\0", stderr: "", code: 0,
		});
		windows.register.mockRejectedValueOnce(refusal);
		const host = harness();
		const added = host.state.addLocalProject(`${path}\\packages\\one`);
		await vi.waitFor(() => expect(host.state.sharedProjectQuestion?.path).toBe("d:\\work\\app"));
		host.state.sharedProjectQuestion!.answer(false);
		await expect(added).rejects.toMatchObject({ name: "ChooseAnotherFolder" });
	});

	it("does not ask again if the retry is refused", async () => {
		const host = harness();
		windows.register.mockRejectedValue(refusal);
		const added = host.state.addLocalProject(path);
		await vi.waitFor(() => expect(host.state.sharedProjectQuestion?.path).toBe(path));
		host.state.sharedProjectQuestion!.answer(true);
		await expect(added).rejects.toBe(refusal);
		expect(host.state.sharedProjectQuestion).toBeNull();
		expect(windows.register).toHaveBeenCalledTimes(2);
	});

	it.each([
		["main", "addLocalProject", { code: refusal.code }],
		["main", "registerLocalProject", refusal],
		["win-popout-one", "addLocalProject", refusal],
	] as const)("never asks for %s %s %o", async (label, action, error) => {
		const host = harness();
		windows.current.mockReturnValue({ label });
		windows.register.mockRejectedValueOnce(error);
		await expect(host.state[action](path)).rejects.toBe(error);
		expect(host.state.sharedProjectQuestion).toBeNull();
		expect(windows.answer).not.toHaveBeenCalled();
		expect(host.state.projects).toHaveLength(0);
	});

	it.each(["backend_project_root_unsafe", "backend_unavailable"])(
		"adds the folder and asks nothing when the backend answers %s", async (code) => {
			const host = harness();
			windows.register.mockRejectedValueOnce({ code });
			await expect(host.state.addLocalProject(path)).resolves.toMatchObject({ path });
			expect(host.state.sharedProjectQuestion).toBeNull();
			expect(windows.answer).not.toHaveBeenCalled();
		},
	);

	it.each(["linux", "macos"] as const)("keeps %s additions independent of the backend", async (os) => {
		setDesktopPlatform(os);
		await harness().state.addLocalProject("/repo/run");
		expect(windows.register).not.toHaveBeenCalled();
	});
});
