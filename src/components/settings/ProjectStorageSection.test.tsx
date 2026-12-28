// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	scan: vi.fn(),
	inspect: vi.fn(),
	reclaim: vi.fn(),
	readAutoRemove: vi.fn(),
	setAutoRemove: vi.fn(),
	dismissAutoRemoveOffer: vi.fn(),
	openSettingsPage: vi.fn(),
}));
vi.mock("@/lib/ipc", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc")>()),
	scanReclaimableWorktrees: (path: string) => mocks.scan(path),
	inspectCheckoutStorage: (path: string) => mocks.inspect(path),
	readWorktreeAutoRemove: (paths: readonly string[]) =>
		mocks.readAutoRemove(paths),
	setWorktreeAutoRemove: (path: string, enabled: boolean) =>
		mocks.setAutoRemove(path, enabled),
	dismissWorktreeAutoRemoveOffer: (path: string) =>
		mocks.dismissAutoRemoveOffer(path),
	reclaimWorktrees: (
		path: string,
		instances: unknown[],
		_protectedRoots: unknown,
		includeIgnored?: readonly string[],
	) =>
		includeIgnored && includeIgnored.length > 0
			? mocks.reclaim(path, instances, { includeIgnored })
			: mocks.reclaim(path, instances),
}));
vi.mock("@/lib/settings/settingsBus", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/settings/settingsBus")>()),
	openSettingsPage: (page?: string) => mocks.openSettingsPage(page),
}));

import { LowDiskSpaceNotice } from "@/components/scm/LowDiskSpaceNotice";
import { ProjectStorageSection } from "@/components/settings/ProjectStorageSection";
import { setLang } from "@/lib/i18n";
import {
	resetWorktreeReclaimStoreForTest,
	scanProjectWorktrees,
	setLowDiskSpace,
} from "@/lib/scm/worktrees/worktreeReclaimStore";
import { useStore } from "@/store";

function instance(name: string) {
	return {
		schemaVersion: 1 as const,
		canonicalPath: `/work/app/.worktrees/${name}`,
		gitCommonDir: "/work/app/.git",
		gitDir: `/work/app/.git/worktrees/${name}`,
		instanceToken: `dwt1_${"a".repeat(31)}${name}`,
	};
}

const MIB = 1024 ** 2;
const SCAN = {
	repositoryPath: "/work/app",
	checkouts: [
		{ instance: instance("1"), branch: "run-1", hold: null, sizeBytes: 300 * MIB },
		{ instance: instance("2"), branch: null, hold: null, sizeBytes: 200 * MIB },
		{ instance: instance("3"), branch: "run-3", hold: "dirty", sizeBytes: null },
		{ instance: instance("4"), branch: "run-4", hold: "locked", sizeBytes: null },
	],
};

const GIB = 1024 * MIB;

interface ScanFixture {
	repositoryPath: string;
	checkouts: {
		instance: ReturnType<typeof instance>;
		branch: string | null;
		hold: string | null;
		sizeBytes: number | null;
	}[];
}

/** The same project as a scan, as an inspection reports it. */
function storageOf(scan: ScanFixture) {
	return {
		repositoryPath: scan.repositoryPath,
		volume: { id: "1", freeBytes: 40 * GIB, totalBytes: 400 * GIB },
		checkouts: [
			{ path: "/work/app", branch: "main", main: true, buildOutputBytes: 2 * GIB, reclaim: null, reclaimReason: null },
			...scan.checkouts.map((checkout, index) => ({
				path: checkout.instance.canonicalPath,
				branch: checkout.branch,
				main: false,
				buildOutputBytes: [6 * GIB, 0, 12 * GIB, 0][index] ?? 0,
				reclaim: checkout,
				reclaimReason: checkout.hold ? null : index === 0 ? "merged" : "no_session",
			})),
		],
	};
}

beforeEach(() => {
	setLang("en");
	mocks.readAutoRemove.mockImplementation((paths: readonly string[]) =>
		Promise.resolve(
			Object.fromEntries(
				paths.map((path) => [path, { enabled: false, offerDismissed: true }]),
			),
		),
	);
	useStore.setState({
		projects: [
			{ id: "app", name: "app", path: "/work/app", kind: "local", isRepo: true },
			{ id: "remote", name: "remote", path: "/srv/app", kind: "ssh", sshHostId: "h", isRepo: true },
		],
	});
});

afterEach(() => {
	cleanup();
	resetWorktreeReclaimStoreForTest();
	mocks.scan.mockReset();
	mocks.inspect.mockReset();
	mocks.reclaim.mockReset();
	mocks.readAutoRemove.mockReset();
	mocks.setAutoRemove.mockReset();
	mocks.dismissAutoRemoveOffer.mockReset();
	mocks.openSettingsPage.mockReset();
	useStore.setState({ projects: [] });
	setLang("ko");
});

describe("ProjectStorageSection", () => {
	it("inspects local projects and shows free space, build output and what is safe to remove", async () => {
		mocks.inspect.mockResolvedValue(storageOf(SCAN));
		render(<ProjectStorageSection />);
		expect(
			await screen.findByText("Build output 20GB · 2 removable free 500MB"),
		).toBeTruthy();
		expect(mocks.inspect.mock.calls).toEqual([["/work/app"]]);
		expect(mocks.scan).not.toHaveBeenCalled();
		expect(screen.getByText("40GB free of 400GB")).toBeTruthy();
		expect(screen.getByRole("meter", { name: "40GB free of 400GB" }).getAttribute("aria-valuenow")).toBe("90");
		expect(screen.getByRole("button", { name: "Remove 2 · 500MB" })).toBeTruthy();
		// One row per worktree: what removing frees, then what stays and why.
		const list = screen.getByText("Kept").closest("div")?.parentElement;
		expect(list?.textContent).toMatch(
			/run-1300MBmerged.*Detached HEAD200MBno session.*Kept.*run-312GBUncommitted or untracked changes.*run-4Locked.*Main checkout\/work\/app2GB/su,
		);
		expect(screen.queryByText(".worktrees/1")).toBeNull();
	});

	it("names each disk's projects when they are on several", async () => {
		useStore.setState({
			projects: [
				{ id: "app", name: "app", path: "/work/app", kind: "local", isRepo: true },
				{ id: "tools", name: "tools", path: "/data/tools", kind: "local", isRepo: true },
			],
		});
		mocks.inspect.mockImplementation(async (path: string) =>
			path === "/work/app"
				? storageOf(SCAN)
				: {
						repositoryPath: "/data/tools",
						volume: { id: "2", freeBytes: 512 * MIB, totalBytes: 2 * GIB },
						checkouts: [],
					},
		);
		render(<ProjectStorageSection />);
		expect(await screen.findByText("40GB free of 400GB · app")).toBeTruthy();
		expect(await screen.findByText("512MB free of 2GB · tools")).toBeTruthy();
	});

	it("removes them only after the in-place confirmation, then looks again the same way", async () => {
		mocks.inspect.mockResolvedValueOnce(storageOf(SCAN));
		render(<ProjectStorageSection />);
		fireEvent.click(await screen.findByRole("button", { name: "Remove 2 · 500MB" }));
		expect(mocks.reclaim).not.toHaveBeenCalled();
		const confirm = screen.getByRole("alertdialog", {
			name: "Remove 2 worktrees and free 500MB? Their branches are kept.",
		});
		mocks.reclaim.mockResolvedValue([
			{ outcome: "removed", freedBytes: 300 * MIB },
			{ outcome: "kept", hold: "in_use" },
		]);
		mocks.inspect.mockResolvedValueOnce(
			storageOf({
				...SCAN,
				checkouts: SCAN.checkouts.slice(1).map((checkout, index) =>
					index === 0 ? { ...checkout, hold: "in_use", sizeBytes: null } : checkout,
				),
			}),
		);
		fireEvent.click(
			Array.from(confirm.querySelectorAll("button")).find(
				(button) => button.textContent === "Remove",
			) as HTMLButtonElement,
		);
		await waitFor(() =>
			expect(screen.getByText("Removed 1 worktree and freed 300MB.")).toBeTruthy(),
		);
		expect(mocks.reclaim).toHaveBeenCalledWith("/work/app", [
			SCAN.checkouts[0].instance,
			SCAN.checkouts[1].instance,
		]);
		expect(
			screen.getByText(
				`Kept ${SCAN.checkouts[1].instance.canonicalPath}: In use by a session or agent`,
			),
		).toBeTruthy();
		expect(mocks.inspect).toHaveBeenCalledTimes(2);
		expect(mocks.scan).not.toHaveBeenCalled();
		expect(await screen.findByText(/No finished worktrees to remove$/u)).toBeTruthy();
	});

	it("says nothing about build output when a project has none", async () => {
		mocks.inspect.mockResolvedValue({
			repositoryPath: "/work/app",
			volume: { id: "1", freeBytes: 40 * GIB, totalBytes: 400 * GIB },
			checkouts: [
				{ path: "/work/app", branch: "main", main: true, buildOutputBytes: 0, reclaim: null, reclaimReason: null },
			],
		});
		render(<ProjectStorageSection />);
		expect(await screen.findByText("No finished worktrees to remove")).toBeTruthy();
		expect(screen.queryByText(/^Build output \d/u)).toBeNull();
	});

	it("names ignored files in the confirmation and sends their digests on opt-in removal", async () => {
		const digest = "a".repeat(64);
		const ignoredCandidate = {
			instance: instance("5"),
			branch: "run-env",
			hold: "ignored_files" as const,
			sizeBytes: 250 * MIB,
			ignoredFiles: { entries: [".env", "output/"], more: 2, digest },
		};
		const withIgnored = {
			...storageOf(SCAN),
			checkouts: [
				...storageOf(SCAN).checkouts,
				{
					path: ignoredCandidate.instance.canonicalPath,
					branch: ignoredCandidate.branch,
					main: false,
					buildOutputBytes: 0,
					reclaim: ignoredCandidate,
					reclaimReason: null,
				},
			],
		};
		mocks.inspect.mockResolvedValueOnce(withIgnored);
		mocks.reclaim.mockResolvedValueOnce([{ outcome: "removed", freedBytes: 250 * MIB }]);
		mocks.inspect.mockResolvedValueOnce(storageOf(SCAN));
		render(<ProjectStorageSection />);

		expect(
			await screen.findByText("Ignored files: .env, output/ and 2 more"),
		).toBeTruthy();
		fireEvent.click(
			screen.getByRole("button", { name: "Remove 1 with ignored files · 250MB" }),
		);
		const dialog = screen.getByRole("alertdialog");
		expect(dialog.textContent).toContain(
			"Remove 1 worktree and its ignored files (250MB)? Its branch is kept; ignored files can't be recovered.",
		);
		expect(dialog.textContent).toContain("run-env");
		expect(dialog.textContent).toContain("Ignored files: .env, output/ and 2 more");
		fireEvent.click(
			screen
				.getAllByRole("button")
				.find((button) => button.textContent === "Remove") as HTMLButtonElement,
		);
		await waitFor(() =>
			expect(screen.getByText("Removed 1 worktree and freed 250MB.")).toBeTruthy(),
		);
		expect(mocks.reclaim).toHaveBeenCalledWith(
			"/work/app",
			[ignoredCandidate.instance],
			{ includeIgnored: [digest] },
		);
	});

	it("names the stayed worktree when its ignored files changed after confirmation", async () => {
		const digest = "a".repeat(64);
		const ignoredCandidate = {
			instance: instance("5"),
			branch: "agent/local-env",
			hold: "ignored_files" as const,
			sizeBytes: 250 * MIB,
			ignoredFiles: { entries: [".env"], more: 0, digest },
		};
		const withIgnored = {
			...storageOf(SCAN),
			checkouts: [
				...storageOf(SCAN).checkouts,
				{
					path: ignoredCandidate.instance.canonicalPath,
					branch: ignoredCandidate.branch,
					main: false,
					buildOutputBytes: 0,
					reclaim: ignoredCandidate,
					reclaimReason: null,
				},
			],
		};
		const updated = {
			...storageOf(SCAN),
			checkouts: [
				...storageOf(SCAN).checkouts,
				{
					path: ignoredCandidate.instance.canonicalPath,
					branch: ignoredCandidate.branch,
					main: false,
					buildOutputBytes: 0,
					reclaim: {
						...ignoredCandidate,
						ignoredFiles: {
							entries: [".env", ".env.local"],
							more: 1,
							digest: "b".repeat(64),
						},
					},
					reclaimReason: null,
				},
			],
		};
		mocks.inspect.mockResolvedValueOnce(withIgnored);
		mocks.reclaim.mockResolvedValueOnce([
			{
				outcome: "kept",
				hold: "ignored_files",
				ignoredFiles: {
					entries: [".env", ".env.local"],
					more: 1,
					digest: "b".repeat(64),
				},
			},
		]);
		mocks.inspect.mockResolvedValueOnce(updated);
		render(<ProjectStorageSection />);
		fireEvent.click(
			await screen.findByRole("button", {
				name: "Remove 1 with ignored files · 250MB",
			}),
		);
		fireEvent.click(
			screen
				.getAllByRole("button")
				.find((button) => button.textContent === "Remove") as HTMLButtonElement,
		);
		expect(
			await screen.findByText(
				"agent/local-env stayed: its ignored files changed after you confirmed.",
			),
		).toBeTruthy();
	});

	it("offers auto-remove once above the threshold, toggles per project, and shows quiet history", async () => {
		const bigScan: ScanFixture = {
			repositoryPath: "/work/app",
			checkouts: [
				{
					instance: instance("big"),
					branch: "agent/big",
					hold: null,
					sizeBytes: 12 * GIB,
				},
			],
		};
		mocks.inspect.mockResolvedValue(storageOf(bigScan));
		mocks.readAutoRemove.mockResolvedValue({
			"/work/app": {
				enabled: false,
				offerDismissed: false,
			},
		});
		mocks.dismissAutoRemoveOffer.mockResolvedValue({
			enabled: false,
			offerDismissed: true,
		});
		mocks.setAutoRemove.mockResolvedValue({
			enabled: true,
			offerDismissed: true,
			lastRemoved: {
				removedCount: 3,
				freedBytes: 480 * MIB,
				removedAtMs: Date.now() - 60 * 60 * 1000,
			},
		});

		render(<ProjectStorageSection />);
		expect(
			await screen.findByText("1 finished worktree takes 12GB."),
		).toBeTruthy();

		// Dismissing hides the one-time offer fact line without enabling the switch.
		fireEvent.click(screen.getByRole("button", { name: "Not now" }));
		await waitFor(() => {
			expect(mocks.dismissAutoRemoveOffer).toHaveBeenCalledWith("/work/app");
		});
		expect(screen.queryByRole("button", { name: "Not now" })).toBeNull();
		expect(screen.queryByText("1 finished worktree takes 12GB.")).toBeNull();

		// Turning on via the per-project switch updates state and displays the quiet history line.
		const toggle = screen.getByRole("switch", {
			name: "Remove finished worktrees",
		});
		expect(toggle.getAttribute("aria-checked")).toBe("false");
		fireEvent.click(toggle);
		await waitFor(() => {
			expect(mocks.setAutoRemove).toHaveBeenCalledWith("/work/app", true);
		});
		expect(
			await screen.findByText(/Removed 3 worktrees \(480MB\) automatically at /),
		).toBeTruthy();
	});

	it("draws nothing without a local Git project", () => {
		useStore.setState({ projects: [] });
		const { container } = render(<ProjectStorageSection />);
		expect(container.textContent).toBe("");
		expect(mocks.inspect).not.toHaveBeenCalled();
	});
});

describe("LowDiskSpaceNotice", () => {
	it("offers the removable worktrees on a low volume and opens Storage", async () => {
		mocks.scan.mockResolvedValue(SCAN);
		await scanProjectWorktrees("/work/app");
		setLowDiskSpace({ projectPaths: ["/work/app"], freeBytes: 4 * 1024 * MIB });
		render(<LowDiskSpaceNotice />);
		expect(screen.getByText("Low disk space: 4GB left")).toBeTruthy();
		expect(
			screen.getByText(
				"2 finished worktrees take 500MB and are safe to remove. Their branches are kept.",
			),
		).toBeTruthy();
		fireEvent.click(screen.getByRole("button", { name: "Review worktrees" }));
		expect(mocks.openSettingsPage).toHaveBeenCalledWith("storage");
		expect(screen.queryByText("Low disk space: 4GB left")).toBeNull();
	});

	it("stays away while there is nothing safe to remove", async () => {
		mocks.scan.mockResolvedValue({ ...SCAN, checkouts: SCAN.checkouts.slice(2) });
		await scanProjectWorktrees("/work/app");
		setLowDiskSpace({ projectPaths: ["/work/app"], freeBytes: 1024 });
		const { container } = render(<LowDiskSpaceNotice />);
		expect(container.textContent).toBe("");
	});
});
