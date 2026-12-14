import { beforeEach, describe, expect, it, vi } from "vitest";
import type {
	BackendUpdateOutcome,
	BackendUpdateProgress,
} from "@/lib/ipc/dureBackendUpdate";
import type { BackendStatus } from "@/lib/platform/backendStatus";
import {
	backendUpdateFailure,
	backendUpdateWaits,
	offersBackendUpdate,
	shownBackendUpdate,
	startBackendUpdate,
	useBackendUpdateStore,
} from "@/lib/platform/backendUpdate";

vi.mock("@/lib/ipc/dureBackendUpdate", () => ({ updateDureBackend: vi.fn() }));
vi.mock("@/lib/platform/backendCompatibilityStore", () => ({
	BACKEND_WATCH_INTERVAL_MS: 60_000,
	recheckBackends: vi.fn(),
}));

beforeEach(() => useBackendUpdateStore.setState({ runs: {} }));

const run = (id: string) => useBackendUpdateStore.getState().runs[id];
const remote = { host: "vm.example.test", port: 22, user: "dure" };
const behind = (profileId: string, version = "0.2.116"): BackendStatus => ({
	profileId,
	remote,
	kind: "behind",
	version,
});

/** An update that waits for `finish`, reporting `stages` first. */
function pendingUpdate(stages: BackendUpdateProgress[]) {
	let finish: (outcome: BackendUpdateOutcome) => void = () => {};
	let report: (progress: BackendUpdateProgress) => void = () => {};
	const update = vi.fn(
		(_id: string, onStage: (progress: BackendUpdateProgress) => void) => {
			report = onStage;
			for (const stage of stages) onStage(stage);
			return new Promise<BackendUpdateOutcome>((resolve) => {
				finish = resolve;
			});
		},
	);
	return {
		update,
		finish: (outcome: BackendUpdateOutcome) => finish(outcome),
		stage: (progress: BackendUpdateProgress) => report(progress),
	};
}

describe("updating a backend from Settings", () => {
	it("shows the stage under way, then the release, and checks the backends again", async () => {
		const { update, finish } = pendingUpdate([
			{ stage: "download", name: "Dure_0.2.121_amd64.deb" },
			{ stage: "install" },
		]);
		const recheck = vi.fn();
		const started = startBackendUpdate(behind("vm-1"), update, recheck);
		expect(run("vm-1")).toEqual({
			basis: "behind:0.2.116",
			phase: "running",
			progress: { stage: "install" },
		});
		await startBackendUpdate(behind("vm-1"), update, recheck);
		expect(update).toHaveBeenCalledTimes(1);
		finish({ kind: "updated", version: "0.2.121", previousVersion: "0.2.116" });
		await started;
		expect(run("vm-1")).toEqual({
			basis: "behind:0.2.116",
			phase: "updated",
			version: "0.2.121",
		});
		expect(recheck).toHaveBeenCalledTimes(1);
	});

	it("drops a stage that arrives after the answer", async () => {
		const pending = pendingUpdate([{ stage: "download" }]);
		const started = startBackendUpdate(behind("vm-1"), pending.update, vi.fn());
		pending.finish({
			kind: "refused",
			code: "release_unavailable",
			message: "",
		});
		await started;
		pending.stage({ stage: "install" });
		expect(run("vm-1")).toMatchObject({ phase: "failed", failure: "release" });
		const again = pendingUpdate([]);
		void startBackendUpdate(behind("vm-1"), again.update, vi.fn());
		expect(again.update).toHaveBeenCalledTimes(1);
	});

	it("keeps what a refusal means and the CLI's sentence, and checks nothing", async () => {
		const recheck = vi.fn();
		await startBackendUpdate(
			behind("vm-1"),
			async () => ({
				kind: "refused",
				code: "backend_install_host_busy",
				message: "another computer is installing or updating Dure on that host",
			}),
			recheck,
		);
		expect(run("vm-1")).toEqual({
			basis: "behind:0.2.116",
			phase: "failed",
			failure: "busy",
			detail: "another computer is installing or updating Dure on that host",
		});
		expect(recheck).not.toHaveBeenCalled();
	});

	it("clears a refusal that only says another update is under way after one watch pass", async () => {
		vi.useFakeTimers();
		try {
			const refused = (code: string) => async () =>
				({ kind: "refused", code, message: "" }) as const;
			await startBackendUpdate(
				behind("vm-1"),
				refused("backend_update_running"),
				vi.fn(),
			);
			await startBackendUpdate(
				behind("vm-2"),
				refused("backend_install_host_busy"),
				vi.fn(),
			);
			await startBackendUpdate(
				behind("vm-3"),
				refused("release_unavailable"),
				vi.fn(),
			);
			vi.advanceTimersByTime(59_999);
			expect(run("vm-1")).toMatchObject({ failure: "running" });
			expect(run("vm-2")).toMatchObject({ failure: "busy" });
			// A run that took its place stays.
			const later = pendingUpdate([]);
			void startBackendUpdate(behind("vm-2"), later.update, vi.fn());
			vi.advanceTimersByTime(1);
			expect(run("vm-1")).toBeUndefined();
			expect(run("vm-2")).toMatchObject({ phase: "running" });
			expect(run("vm-3")).toMatchObject({ failure: "release" });
		} finally {
			vi.useRealTimers();
		}
	});

	it("runs each backend's update on its own", async () => {
		const first = pendingUpdate([]);
		const second = pendingUpdate([{ stage: "connect" }]);
		const one = startBackendUpdate(behind("vm-1"), first.update, vi.fn());
		const two = startBackendUpdate(behind("vm-2"), second.update, vi.fn());
		expect(run("vm-1")).toMatchObject({ phase: "running", progress: null });
		expect(run("vm-2")).toMatchObject({
			phase: "running",
			progress: { stage: "connect" },
		});
		first.finish({ kind: "refused", code: "release_unavailable", message: "" });
		second.finish({
			kind: "updated",
			version: "0.2.121",
			previousVersion: null,
		});
		await Promise.all([one, two]);
		expect(run("vm-1")).toMatchObject({ phase: "failed", failure: "release" });
		expect(run("vm-2")).toMatchObject({ phase: "updated", version: "0.2.121" });
	});
});

describe("the run a row shows", () => {
	const ended = {
		basis: "behind:0.2.116",
		phase: "failed",
		failure: "busy",
		detail: "",
	} as const;

	it("is an ended run while the backend stands as it did", () => {
		expect(shownBackendUpdate(behind("vm-1"), ended)).toBe(ended);
		const updated = {
			basis: "behind:0.2.116",
			phase: "updated",
			version: "0.2.121",
		} as const;
		expect(shownBackendUpdate(behind("vm-1"), updated)).toBe(updated);
	});

	it("gives way to the status once the backend is read anew", () => {
		for (const status of [
			behind("vm-1", "0.2.118"),
			{ profileId: "vm-1", remote, kind: "current", version: "0.2.121" },
			{ profileId: "vm-1", remote, kind: "unreachable" },
		] satisfies BackendStatus[])
			expect(shownBackendUpdate(status, ended)).toBeUndefined();
	});

	it("is always one under way", () => {
		const running = {
			basis: "behind:0.2.116",
			phase: "running",
			progress: null,
		} as const;
		expect(
			shownBackendUpdate(
				{ profileId: "vm-1", remote, kind: "unreachable" },
				running,
			),
		).toBe(running);
		expect(shownBackendUpdate(behind("vm-1"), undefined)).toBeUndefined();
	});
});

describe("what a refusal means", () => {
	it.each([
		["backend_install_host_is_mac", "mac"],
		["backend_install_libc_unsupported", "system"],
		["backend_install_disk_insufficient", "room"],
		["backend_update_running", "running"],
		["backend_install_ssh_failed", "connection"],
		["release_signature_invalid", "release"],
		["backend_install_downgrade_refused", "newer"],
		["backend_install_host_failed", "other"],
		["backend_update_failed", "other"],
		["constructor", "other"],
	])("%s is %s", (code, failure) => {
		expect(backendUpdateFailure(code)).toBe(failure);
	});
});

describe("which refusals are only waiting", () => {
	it("another update of the host under way, and nothing that went wrong", () => {
		expect(backendUpdateWaits("busy")).toBe(true);
		expect(backendUpdateWaits("running")).toBe(true);
		for (const failure of [
			"mac",
			"system",
			"room",
			"connection",
			"release",
			"newer",
			"other",
		] as const)
			expect(backendUpdateWaits(failure)).toBe(false);
	});
});

describe("which backends offer Update", () => {
	const status = (kind: BackendStatus["kind"]) => ({ kind }) as BackendStatus;
	it("those on an older release, and no others", () => {
		expect(offersBackendUpdate(status("behind"))).toBe(true);
		expect(offersBackendUpdate(status("outdated"))).toBe(true);
		for (const kind of ["current", "unreachable", "checking"] as const)
			expect(offersBackendUpdate(status(kind))).toBe(false);
	});
});
