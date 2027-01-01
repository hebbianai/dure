import { beforeEach, describe, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import type {
	BackendActionOutcome,
	BackendUpdateProgress,
} from "@/lib/ipc/dureBackendActions";
import {
	type BackendAction,
	type BackendActionFailure,
	type BackendActionRun,
	type BackendActionSubject,
	backendActionFailure,
	backendActionFailureIsFact,
	backendActionWaits,
	hostRunKey,
	noteBackendSetupChecked,
	offeredBackendAction,
	shownBackendAction,
	shownBackendStatusKind,
	startBackendAction,
	startBackendPinAgain,
	startBackendSetup,
	useBackendActionStore,
} from "@/lib/platform/backendActions";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import type { BackendStatus } from "@/lib/platform/backendStatus";

vi.mock("@/lib/ipc/dureBackendActions", () => ({
	updateDureBackend: vi.fn(),
	repinDureBackend: vi.fn(),
	pinDureBackendAgain: vi.fn(),
}));
vi.mock("@/lib/ssh/sshHostTrust", () => ({
	askOnSshKeyCard: vi.fn(),
	sshKeyCardAnswered: vi.fn(),
}));
vi.mock("@/lib/platform/backendCompatibilityStore", async () => {
	const { create } = await import("zustand");
	return {
		BACKEND_WATCH_INTERVAL_MS: 60_000,
		recheckBackends: vi.fn(),
		useBackendCompatibilityStore: create(() => ({
			backends: [] as BackendStatus[],
		})),
	};
});

beforeEach(() => useBackendActionStore.setState({ runs: {}, stopsAtLogout: {} }));

const run = (id: string) => useBackendActionStore.getState().runs[id];
const remote = { host: "vm.example.test", port: 22, user: "dure" };
const behind = (profileId: string, version = "0.2.116"): BackendStatus => ({
	profileId,
	remote,
	kind: "behind",
	version,
});

/** An update that waits for `finish`, reporting `stages` first. */
function pendingUpdate(stages: BackendUpdateProgress[]) {
	let finish: (outcome: BackendActionOutcome) => void = () => {};
	let report: (progress: BackendUpdateProgress) => void = () => {};
	const update = vi.fn(
		(
			_subject: BackendActionSubject,
			onStage: (progress: BackendUpdateProgress) => void,
		) => {
			report = onStage;
			for (const stage of stages) onStage(stage);
			return new Promise<BackendActionOutcome>((resolve) => {
				finish = resolve;
			});
		},
	);
	return {
		update,
		finish: (outcome: BackendActionOutcome) => finish(outcome),
		stage: (progress: BackendUpdateProgress) => report(progress),
	};
}

describe("updating a backend from Settings", () => {
	it("shows the stage under way, then the release, and checks the backends again", async () => {
		const { update, finish } = pendingUpdate([
			{ stage: "download", name: "Dure_backend_0.2.121_linux_x86_64.tar.gz" },
			{ stage: "install" },
		]);
		const recheck = vi.fn();
		const started = startBackendAction(
			behind("vm-1"),
			"update",
			update,
			recheck,
		);
		expect(run("vm-1")).toEqual({
			action: "update",
			basis: "behind:0.2.116",
			phase: "running",
			progress: { stage: "install" },
		});
		await startBackendAction(behind("vm-1"), "update", update, recheck);
		expect(update).toHaveBeenCalledTimes(1);
		finish({ kind: "done", version: "0.2.121" });
		await started;
		expect(run("vm-1")).toEqual({
			action: "update",
			basis: "behind:0.2.116",
			phase: "done",
			version: "0.2.121",
		});
		expect(recheck).toHaveBeenCalledTimes(1);
	});

	it("drops a stage that arrives after the answer", async () => {
		const pending = pendingUpdate([{ stage: "download" }]);
		const started = startBackendAction(
			behind("vm-1"),
			"update",
			pending.update,
			vi.fn(),
		);
		pending.finish({
			kind: "refused",
			code: "release_unavailable",
			message: "",
		});
		await started;
		pending.stage({ stage: "install" });
		expect(run("vm-1")).toMatchObject({ phase: "failed", failure: "release" });
		const again = pendingUpdate([]);
		void startBackendAction(behind("vm-1"), "update", again.update, vi.fn());
		expect(again.update).toHaveBeenCalledTimes(1);
	});

	it("keeps what a refusal means and the CLI's sentence, and checks nothing", async () => {
		const recheck = vi.fn();
		await startBackendAction(
			behind("vm-1"),
			"update",
			async () => ({
				kind: "refused",
				code: "backend_install_host_busy",
				message: "another computer is installing or updating Dure on that host",
			}),
			recheck,
		);
		expect(run("vm-1")).toEqual({
			action: "update",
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
			await startBackendAction(
				behind("vm-1"),
				"update",
				refused("backend_update_running"),
				vi.fn(),
			);
			await startBackendAction(
				behind("vm-2"),
				"update",
				refused("backend_install_host_busy"),
				vi.fn(),
			);
			await startBackendAction(
				behind("vm-3"),
				"update",
				refused("release_unavailable"),
				vi.fn(),
			);
			vi.advanceTimersByTime(59_999);
			expect(run("vm-1")).toMatchObject({ failure: "running" });
			expect(run("vm-2")).toMatchObject({ failure: "busy" });
			// A run that took its place stays.
			const later = pendingUpdate([]);
			void startBackendAction(behind("vm-2"), "update", later.update, vi.fn());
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
		const one = startBackendAction(
			behind("vm-1"),
			"update",
			first.update,
			vi.fn(),
		);
		const two = startBackendAction(
			behind("vm-2"),
			"update",
			second.update,
			vi.fn(),
		);
		expect(run("vm-1")).toMatchObject({ phase: "running", progress: null });
		expect(run("vm-2")).toMatchObject({
			phase: "running",
			progress: { stage: "connect" },
		});
		first.finish({ kind: "refused", code: "release_unavailable", message: "" });
		second.finish({ kind: "done", version: "0.2.121" });
		await Promise.all([one, two]);
		expect(run("vm-1")).toMatchObject({ phase: "failed", failure: "release" });
		expect(run("vm-2")).toMatchObject({ phase: "done", version: "0.2.121" });
	});
});

describe("the run a row shows", () => {
	const ended = {
		action: "update",
		basis: "behind:0.2.116",
		phase: "failed",
		failure: "busy",
		detail: "",
	} as const;

	it("is an ended run while the backend stands as it did", () => {
		expect(shownBackendAction(behind("vm-1"), ended)).toBe(ended);
		const updated = {
			action: "update",
			basis: "behind:0.2.116",
			phase: "done",
			version: "0.2.121",
		} as const;
		expect(shownBackendAction(behind("vm-1"), updated)).toBe(updated);
	});

	it("gives way to the status once the backend is read anew", () => {
		for (const status of [
			behind("vm-1", "0.2.118"),
			{
				profileId: "vm-1",
				remote,
				kind: "current",
				version: "0.2.121",
			},
			{
				profileId: "vm-1",
				remote,
				kind: "unreachable",
			},
		] satisfies BackendStatus[])
			expect(shownBackendAction(status, ended)).toBeUndefined();
	});

	it("is always one under way", () => {
		const running = {
			action: "update",
			basis: "behind:0.2.116",
			phase: "running",
			progress: null,
		} as const;
		expect(
			shownBackendAction(
				{
					profileId: "vm-1",
					remote,
					kind: "unreachable",
				},
				running,
			),
		).toBe(running);
		expect(shownBackendAction(behind("vm-1"), undefined)).toBeUndefined();
	});
});

describe("what a refusal means", () => {
	it.each([
		["update", "backend_install_host_is_mac", "mac"],
		["update", "backend_install_libc_unsupported", "system"],
		["update", "backend_install_disk_insufficient", "room"],
		["update", "backend_install_host_busy", "busy"],
		["update", "backend_update_running", "running"],
		["update", "backend_install_ssh_failed", "connection"],
		["update", "release_signature_invalid", "release"],
		["update", "backend_install_downgrade_refused", "newer"],
		["update", "backend_install_lingering_refused", "lingering"],
		["setup", "backend_install_lingering_refused", "lingering"],
		["update", "backend_install_host_failed", "other"],
		["update", "backend_profiles_repin_other_backend", "other"],
		["update", "backend_update_failed", "other"],
		["update", "constructor", "other"],
		["repin", "backend_update_running", "running"],
		["repin", "backend_profiles_add_ssh_failed", "connection"],
		["repin", "backend_profiles_add_no_backend", "noBackend"],
		["repin", "backend_profiles_repin_other_backend", "otherBackend"],
		["repin", "backend_install_host_is_mac", "other"],
		["repin", "backend_update_failed", "other"],
		["repin", "constructor", "other"],
		["pinAgain", "backend_update_running", "running"],
		["pinAgain", "backend_update_cli_unavailable", "cli"],
		["pinAgain", "backend_profiles_add_ssh_failed", "connection"],
		["pinAgain", "backend_profiles_add_no_backend", "noBackend"],
		["pinAgain", "backend_profiles_add_host_key_unknown", "hostKey"],
		["pinAgain", "backend_profiles_add_host_key_changed", "keysChanged"],
		["pinAgain", "backend_profiles_add_host_key_certified_only", "certified"],
		["pinAgain", "backend_profiles_add_password_auth", "password"],
		["pinAgain", "backend_profiles_add_key_unavailable", "keyFile"],
		["pinAgain", "backend_profiles_add_profile_exists", "other"],
		["pinAgain", "backend_profiles_repin_other_backend", "other"],
		["pinAgain", "constructor", "other"],
	] satisfies [BackendAction, string, BackendActionFailure][])(
		"%s: %s is %s, and its row says so",
		(action, code, failure) => {
			expect(backendActionFailure(action, { code })).toBe(failure);
			const key = `settings.backends.${action}.failed.${failure}`;
			expect(t(key)).not.toBe(key);
		},
	);

	it.each(["setup", "update", "repin", "pinAgain"] as const)(
		"%s: a server that refused is on, so the connection isn't blamed",
		(action) => {
			const code = "backend_profiles_add_ssh_failed";
			const login = { reason: "noAgent" } as const;
			expect(backendActionFailure(action, { code, login })).toBe("login");
			expect(backendActionFailure(action, { code, serverKeyRefused: true })).toBe("serverKey");
			expect(backendActionFailure(action, { code: "backend_update_running", login })).toBe("running");
			for (const failure of ["login", "serverKey"]) {
				const key = `settings.backends.${action}.failed.${failure}`;
				expect(t(key)).not.toBe(key);
			}
		},
	);
});

describe("whether agents on a Host stop at logout", () => {
	const stops = (hostId: string) =>
		useBackendActionStore.getState().stopsAtLogout[hostId] === true;

	it("is the latest check's word, until a Set up there starts", async () => {
		noteBackendSetupChecked("ssh-gpu", { refusal: null, stopsAtLogout: true });
		expect(stops("ssh-gpu")).toBe(true);
		expect(stops("ssh-build")).toBe(false);
		noteBackendSetupChecked("ssh-gpu", { refusal: null, stopsAtLogout: false });
		expect(stops("ssh-gpu")).toBe(false);

		noteBackendSetupChecked("ssh-gpu", { refusal: null, stopsAtLogout: true });
		noteBackendSetupChecked("ssh-build", { refusal: null, stopsAtLogout: true });
		// The install asks the host first: the host may let the user linger
		// and still refuse the install, as busy, so the run speaks for it.
		const setup = pendingUpdate([]);
		void startBackendSetup("ssh-gpu", "gpu", setup.update, vi.fn());
		expect(stops("ssh-gpu")).toBe(false);
		expect(stops("ssh-build")).toBe(true);
		setup.finish({
			kind: "refused",
			code: "backend_install_lingering_refused",
			message: "",
		});
		await vi.waitFor(() =>
			expect(run(hostRunKey("ssh-gpu"))).toMatchObject({ failure: "lingering" }),
		);
		expect(stops("ssh-gpu")).toBe(false);
	});
});

describe("which refusals are only waiting", () => {
	it("another update of the host under way, and nothing that went wrong", () => {
		expect(backendActionWaits("busy")).toBe(true);
		expect(backendActionWaits("running")).toBe(true);
		for (const failure of [
			"mac",
			"system",
			"room",
			"connection",
			"release",
			"newer",
			"noBackend",
			"otherBackend",
			"other",
		] as const)
			expect(backendActionWaits(failure)).toBe(false);
	});
});

describe("which action a backend offers", () => {
	const status = (kind: BackendStatus["kind"]) => ({ kind }) as BackendStatus;
	it("Update on an older release, Pin again once replaced, and nothing else", () => {
		expect(offeredBackendAction(status("behind"))).toBe("update");
		expect(offeredBackendAction(status("outdated"))).toBe("update");
		expect(offeredBackendAction(status("replaced"))).toBe("repin");
		for (const kind of ["current", "unreachable", "checking"] as const)
			expect(offeredBackendAction(status(kind))).toBeNull();
	});

	it("Pin again… for a profile that pins no host key only where it is linked to a Host", () => {
		const notPinned = (hostId: string | null): BackendStatus => ({
			profileId: "vm-1",
			remote,
			kind: "notPinned",
			hostId,
		});
		expect(offeredBackendAction(notPinned("ssh-vm"))).toBe("pinAgain");
		expect(offeredBackendAction(notPinned(null))).toBeNull();
	});

	it("the one under way; none once it succeeded or met a refusal it can't get past", () => {
		const run = (fields: object) =>
			({ action: "repin", basis: "replaced:", ...fields }) as BackendActionRun;
		const replaced = status("replaced");
		expect(
			offeredBackendAction(
				status("behind"),
				run({ phase: "running", progress: null }),
			),
		).toBe("repin");
		expect(
			offeredBackendAction(replaced, run({ phase: "done", version: null })),
		).toBeNull();
		expect(
			offeredBackendAction(
				replaced,
				run({ phase: "failed", failure: "otherBackend", detail: "" }),
			),
		).toBeNull();
		expect(
			offeredBackendAction(
				replaced,
				run({ phase: "failed", failure: "connection", detail: "" }),
			),
		).toBe("repin");
	});

	it("offers no Set up on a host the backend doesn't run on, and Set up again after a failure", () => {
		const run = (fields: object) =>
			({ basis: "absent", ...fields }) as BackendActionRun;
		for (const failure of ["mac", "system"] as const) {
			expect(backendActionFailureIsFact(failure)).toBe(true);
			expect(
				offeredBackendAction(
					undefined,
					run({ action: "setup", phase: "failed", failure, detail: "" }),
				),
			).toBeNull();
		}
		for (const failure of ["room", "connection", "hostKey"] as const) {
			expect(backendActionFailureIsFact(failure)).toBe(false);
			expect(
				offeredBackendAction(
					undefined,
					run({ action: "setup", phase: "failed", failure, detail: "" }),
				),
			).toBe("setup");
		}
	});
});

describe("the status a row shows", () => {
	it("is being checked once an action succeeded, until the watch reads it anew", () => {
		const replaced: BackendStatus = {
			profileId: "vm-1",
			remote,
			kind: "replaced",
		};
		const run = (phase: "done" | "running") =>
			({
				action: "repin",
				basis: "replaced:",
				phase,
				...(phase === "done" ? { version: null } : { progress: null }),
			}) as BackendActionRun;
		expect(shownBackendStatusKind(replaced, run("done"))).toBe("checking");
		expect(shownBackendStatusKind(replaced, run("running"))).toBe("replaced");
		expect(shownBackendStatusKind(replaced, undefined)).toBe("replaced");
	});
});

describe("ended runs", () => {
	const replaced: BackendStatus = {
		profileId: "vm-1",
		remote,
		kind: "replaced",
	};
	const watchReads = (backends: BackendStatus[]) =>
		useBackendCompatibilityStore.setState({ backends });

	it("are forgotten once the backend stands otherwise, so replaced again offers Pin again anew", async () => {
		watchReads([replaced]);
		await startBackendAction(
			replaced,
			"repin",
			async () => ({ kind: "done", version: null }),
			vi.fn(),
		);
		watchReads([replaced]);
		expect(run("vm-1")).toMatchObject({ phase: "done" });
		watchReads([
			{
				profileId: "vm-1",
				remote,
				kind: "current",
				version: "0.2.124",
			},
		]);
		expect(run("vm-1")).toBeUndefined();
		watchReads([replaced]);
		expect(shownBackendAction(replaced, run("vm-1"))).toBeUndefined();
	});

	it("that succeeded are forgotten after one watch pass even if the backend reads the same", async () => {
		vi.useFakeTimers();
		try {
			watchReads([replaced]);
			await startBackendAction(
				replaced,
				"repin",
				async () => ({ kind: "done", version: null }),
				vi.fn(),
			);
			vi.advanceTimersByTime(59_999);
			expect(run("vm-1")).toMatchObject({ phase: "done" });
			vi.advanceTimersByTime(1);
			expect(run("vm-1")).toBeUndefined();
		} finally {
			vi.useRealTimers();
		}
	});

	it("stay while under way, or while the backend still stands as it did", async () => {
		const pending = pendingUpdate([]);
		void startBackendAction(behind("vm-2"), "update", pending.update, vi.fn());
		await startBackendAction(
			behind("vm-3"),
			"update",
			async () => ({
				kind: "refused",
				code: "release_unavailable",
				message: "",
			}),
			vi.fn(),
		);
		watchReads([behind("vm-3")]);
		expect(run("vm-2")).toMatchObject({ phase: "running" });
		expect(run("vm-3")).toMatchObject({ phase: "failed" });
	});
});

describe("re-pinning a backend from Settings", () => {
	const replaced: BackendStatus = {
		profileId: "vm-1",
		remote,
		kind: "replaced",
	};

	it("runs the re-pin, then checks the backends again", async () => {
		const repin = vi.fn(async () => ({ kind: "done", version: null }) as const);
		const recheck = vi.fn();
		const started = startBackendAction(replaced, "repin", repin, recheck);
		expect(run("vm-1")).toEqual({
			action: "repin",
			basis: "replaced:",
			phase: "running",
			progress: null,
		});
		await started;
		expect(repin).toHaveBeenCalledWith(
			{ profileId: "vm-1" },
			expect.any(Function),
		);
		expect(run("vm-1")).toEqual({
			action: "repin",
			basis: "replaced:",
			phase: "done",
			version: null,
		});
		expect(recheck).toHaveBeenCalledTimes(1);
	});

	it("keeps what a refusal means, and waits on one already running elsewhere", async () => {
		vi.useFakeTimers();
		try {
			await startBackendAction(
				replaced,
				"repin",
				async () => ({
					kind: "refused",
					code: "backend_profiles_repin_other_backend",
					message: "that host now runs another backend",
				}),
				vi.fn(),
			);
			expect(run("vm-1")).toMatchObject({
				action: "repin",
				phase: "failed",
				failure: "otherBackend",
				detail: "that host now runs another backend",
			});
			await startBackendAction(
				{ ...replaced, profileId: "vm-2" },
				"repin",
				async () => ({
					kind: "refused",
					code: "backend_update_running",
					message: "",
				}),
				vi.fn(),
			);
			vi.advanceTimersByTime(60_000);
			expect(run("vm-1")).toMatchObject({ failure: "otherBackend" });
			expect(run("vm-2")).toBeUndefined();
		} finally {
			vi.useRealTimers();
		}
	});
});

describe("pinning a backend that pins no host key again", () => {
	const notPinned: BackendStatus = {
		profileId: "vm-1",
		remote,
		kind: "notPinned",
		hostId: "ssh-vm",
	};
	const host = {
		id: "ssh-vm",
		name: "VM",
		host: "vm.example.test",
		port: 22,
		user: "dure",
		auth: "auto" as const,
	};
	const fingerprint = `SHA256:${"k".repeat(43)}`;
	const pinned = async () => ({ kind: "done", version: null }) as const;

	it("pins at once from a key the app already trusts, and asks nothing", async () => {
		const pin = vi.fn(pinned);
		const onCard = vi.fn();
		const answered = vi.fn();
		const recheck = vi.fn();
		await startBackendPinAgain(notPinned, host, onCard, {
			ask: async () => ({ state: "trusted" }),
			answered,
			pin,
			recheck,
		});
		expect(pin).toHaveBeenCalledWith(
			{ profileId: "vm-1", hostId: "ssh-vm" },
			expect.any(Function),
		);
		expect(onCard).not.toHaveBeenCalled();
		expect(answered).not.toHaveBeenCalled();
		expect(run("vm-1")).toEqual({
			action: "pinAgain",
			basis: "notPinned:",
			phase: "done",
			version: null,
		});
		expect(recheck).toHaveBeenCalledTimes(1);
	});

	it("waits on the Host's key card, and pins only once the person accepts the key", async () => {
		let answer: (value: "accepted" | "declined") => void = () => {};
		const answered = vi.fn(
			() =>
				new Promise<"accepted" | "declined">((resolve) => {
					answer = resolve;
				}),
		);
		let seenWhilePinning: BackendActionRun | undefined;
		const pin = vi.fn(async () => {
			seenWhilePinning = run("vm-1");
			return pinned();
		});
		const onCard = vi.fn();
		const started = startBackendPinAgain(notPinned, host, onCard, {
			ask: async () => ({ state: "waiting", fingerprint }),
			answered,
			pin,
			recheck: vi.fn(),
		});
		await vi.waitFor(() => expect(onCard).toHaveBeenCalledTimes(1));
		expect(answered).toHaveBeenCalledWith("ssh-vm", fingerprint);
		expect(run("vm-1")).toEqual({
			action: "pinAgain",
			basis: "notPinned:",
			phase: "running",
			progress: { stage: "key", name: "VM" },
		});
		expect(pin).not.toHaveBeenCalled();
		answer("accepted");
		await started;
		expect(pin).toHaveBeenCalledTimes(1);
		// While it pins, the row no longer says it waits on the card.
		expect(seenWhilePinning).toMatchObject({ phase: "running", progress: null });
		expect(run("vm-1")).toMatchObject({ phase: "done" });
	});

	it("ends a run whose own step failed, instead of leaving it under way", async () => {
		await startBackendPinAgain(notPinned, host, vi.fn(), {
			ask: async () => ({ state: "waiting", fingerprint }),
			answered: async () => {
				throw new Error("can't hear key trust changes");
			},
			pin: vi.fn(pinned),
			recheck: vi.fn(),
		});
		expect(run("vm-1")).toMatchObject({
			action: "pinAgain",
			phase: "failed",
			failure: "other",
			detail: "can't hear key trust changes",
		});
		expect(offeredBackendAction(notPinned, run("vm-1"))).toBe("pinAgain");
	});

	it("leaves everything as it was when the person declines the key", async () => {
		const pin = vi.fn(pinned);
		const recheck = vi.fn();
		await startBackendPinAgain(notPinned, host, vi.fn(), {
			ask: async () => ({ state: "waiting", fingerprint }),
			answered: async () => "declined",
			pin,
			recheck,
		});
		expect(pin).not.toHaveBeenCalled();
		expect(recheck).not.toHaveBeenCalled();
		expect(run("vm-1")).toBeUndefined();
		expect(offeredBackendAction(notPinned, run("vm-1"))).toBe("pinAgain");
	});

	it("lets the CLI refuse where no card asks, so a key the app doesn't trust is never pinned", async () => {
		for (const state of ["declined", "otherwise", "unread"] as const) {
			useBackendActionStore.setState({ runs: {} });
			await startBackendPinAgain(notPinned, host, vi.fn(), {
				ask: async () => ({ state }),
				answered: vi.fn(),
				pin: async () => ({
					kind: "refused",
					code: "backend_profiles_add_host_key_unknown",
					message: "no key is trusted for that SSH host",
				}),
				recheck: vi.fn(),
			});
			expect(run("vm-1")).toMatchObject({
				action: "pinAgain",
				phase: "failed",
				failure: "hostKey",
				detail: "no key is trusted for that SSH host",
			});
			// A refusal it can get past: Pin again… stays on the row.
			expect(offeredBackendAction(notPinned, run("vm-1"))).toBe("pinAgain");
		}
	});

	it("runs once at a time for a backend", async () => {
		let answer: (value: "accepted" | "declined") => void = () => {};
		const pin = vi.fn(pinned);
		const ask = vi.fn(async () => ({ state: "waiting", fingerprint }) as const);
		const answered = () =>
			new Promise<"accepted" | "declined">((resolve) => {
				answer = resolve;
			});
		const first = startBackendPinAgain(notPinned, host, vi.fn(), {
			ask,
			answered,
			pin,
			recheck: vi.fn(),
		});
		await startBackendPinAgain(notPinned, host, vi.fn(), {
			ask,
			answered,
			pin,
			recheck: vi.fn(),
		});
		expect(ask).toHaveBeenCalledTimes(1);
		await vi.waitFor(() => expect(run("vm-1")?.phase).toBe("running"));
		answer("accepted");
		await first;
		expect(pin).toHaveBeenCalledTimes(1);
	});
});
