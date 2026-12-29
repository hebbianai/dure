import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => {
	const channels: { onmessage?: (value: unknown) => void }[] = [];
	return {
		invoke: vi.fn(),
		channels,
		Channel: class {
			onmessage?: (value: unknown) => void;
			constructor() {
				channels.push(this);
			}
		},
	};
});
vi.mock("@tauri-apps/api/core", () => ({
	invoke: mocks.invoke,
	Channel: mocks.Channel,
}));

import {
	checkDureBackendSetup,
	pinDureBackendAgain,
	removeDureBackendProfile,
	repinDureBackend,
	repinDureBackendIfUpdated,
	setupDureBackend,
	updateDureBackend,
} from "@/lib/ipc/dureBackendActions";

beforeEach(() => {
	mocks.invoke.mockReset();
	mocks.channels.length = 0;
});

describe("updating a backend", () => {
	it("passes each known stage on, then the release now running", async () => {
		mocks.invoke.mockImplementation(async () => {
			const [channel] = mocks.channels;
			channel?.onmessage?.({
				stage: "download",
				name: "Dure_backend_0.2.121_linux_x86_64.tar.gz",
			});
			channel?.onmessage?.({ stage: "reboot" });
			channel?.onmessage?.("install");
			channel?.onmessage?.({ stage: "install" });
			return { version: "0.2.121" };
		});
		const stages: unknown[] = [];
		await expect(
			updateDureBackend("vm-1", (stage) => stages.push(stage)),
		).resolves.toEqual({ kind: "done", version: "0.2.121" });
		expect(stages).toEqual([
			{ stage: "download", name: "Dure_backend_0.2.121_linux_x86_64.tar.gz" },
			{ stage: "install" },
		]);
		expect(mocks.invoke).toHaveBeenCalledWith("dure_backend_update", {
			profileId: "vm-1",
			onStage: mocks.channels[0],
		});
	});

	it("keeps the CLI's code and sentence when it refuses", async () => {
		mocks.invoke.mockRejectedValue({
			code: "backend_install_host_busy",
			message: "another computer is installing or updating Dure on that host",
		});
		await expect(updateDureBackend("vm-1", () => {})).resolves.toEqual({
			kind: "refused",
			code: "backend_install_host_busy",
			message: "another computer is installing or updating Dure on that host",
		});
	});

	it("calls anything else a failed update", async () => {
		mocks.invoke.mockRejectedValueOnce("full_window_required");
		await expect(updateDureBackend("vm-1", () => {})).resolves.toEqual({
			kind: "refused",
			code: "backend_update_failed",
			message: "full_window_required",
		});
		mocks.invoke.mockResolvedValueOnce({ version: 121 });
		await expect(updateDureBackend("vm-1", () => {})).resolves.toMatchObject({
			kind: "refused",
			code: "backend_update_failed",
		});
	});
});

describe("re-pinning a backend", () => {
	it("pins the profile to the backend running there, with no release to tell", async () => {
		mocks.invoke.mockResolvedValue(null);
		await expect(repinDureBackend("vm-1")).resolves.toEqual({
			kind: "done",
			version: null,
		});
		expect(mocks.invoke).toHaveBeenCalledWith("dure_backend_repin", {
			profileId: "vm-1",
		});
	});

	it("follows an update with its own command, and keeps the releases an older one names", async () => {
		mocks.invoke.mockRejectedValue({
			code: "backend_profiles_repin_older_release",
			message: "it runs Dure 0.2.120, and this profile pinned 0.2.131",
			releases: { running: "0.2.120", pinned: "0.2.131" },
		});
		await expect(repinDureBackendIfUpdated("vm-1")).resolves.toEqual({
			kind: "refused",
			code: "backend_profiles_repin_older_release",
			message: "it runs Dure 0.2.120, and this profile pinned 0.2.131",
			releases: { running: "0.2.120", pinned: "0.2.131" },
		});
		expect(mocks.invoke).toHaveBeenCalledWith(
			"dure_backend_repin_if_updated",
			{ profileId: "vm-1" },
		);

		// Releases it can't read are left out; the refusal stands.
		mocks.invoke.mockRejectedValue({
			code: "backend_profiles_repin_older_release",
			message: "older",
			releases: { running: "0.2", pinned: "0.2.131" },
		});
		await expect(repinDureBackendIfUpdated("vm-1")).resolves.toEqual({
			kind: "refused",
			code: "backend_profiles_repin_older_release",
			message: "older",
		});
	});

	it("keeps the CLI's code and sentence when it refuses", async () => {
		mocks.invoke.mockRejectedValue({
			code: "backend_profiles_repin_other_backend",
			message:
				"that host now runs another backend than the one this profile pins",
		});
		await expect(repinDureBackend("vm-1")).resolves.toEqual({
			kind: "refused",
			code: "backend_profiles_repin_other_backend",
			message:
				"that host now runs another backend than the one this profile pins",
		});
	});
});

describe("pinning a backend that pins no host key again", () => {
	it("names the Host it is linked to and the profile, and keeps the CLI's refusal", async () => {
		mocks.invoke.mockResolvedValueOnce(null);
		await expect(pinDureBackendAgain("ssh-vm", "vm-1")).resolves.toEqual({
			kind: "done",
			version: null,
		});
		expect(mocks.invoke).toHaveBeenCalledWith("dure_backend_pin_again", {
			hostId: "ssh-vm",
			profileId: "vm-1",
		});
		mocks.invoke.mockRejectedValueOnce({
			code: "backend_profiles_add_host_key_unknown",
			message: "no key is trusted for that SSH host",
		});
		await expect(pinDureBackendAgain("ssh-vm", "vm-1")).resolves.toEqual({
			kind: "refused",
			code: "backend_profiles_add_host_key_unknown",
			message: "no key is trusted for that SSH host",
		});
	});
});

describe("setting a backend up on a Host", () => {
	it("keeps only a valid removal pause summary on setup", async () => {
		const paused = { count: 1, scheduleId: "daily", revision: 7 };
		for (const summary of [paused, { count: 3 }]) {
			mocks.invoke.mockResolvedValue({ version: "1", removalPausedSchedules: summary });
			await expect(setupDureBackend("ssh-vm", "build", vi.fn())).resolves.toEqual({
				kind: "done", version: "1", removalPausedSchedules: summary,
			});
		}
		for (const summary of [{ count: 0 }, { count: -1 }, { ...paused, scheduleId: "a; echo" }, { ...paused, revision: -1 }]) {
			mocks.invoke.mockResolvedValue({ version: "1", removalPausedSchedules: summary });
			await expect(setupDureBackend("ssh-vm", "build", vi.fn())).resolves.toEqual({ kind: "done", version: "1" });
		}
	});

	it("names the Host and the profile, passes each stage on, then the release it installed", async () => {
		mocks.invoke.mockImplementation(async () => {
			mocks.channels[0]?.onmessage?.({ stage: "connect" });
			return { version: "0.2.131" };
		});
		const stages: unknown[] = [];
		await expect(
			setupDureBackend("ssh-vm", "build-box", (stage) => stages.push(stage)),
		).resolves.toEqual({ kind: "done", version: "0.2.131" });
		expect(stages).toEqual([{ stage: "connect" }]);
		expect(mocks.invoke).toHaveBeenCalledWith("dure_backend_setup", {
			hostId: "ssh-vm",
			profileId: "build-box",
			onStage: mocks.channels[0],
		});
	});

	it("keeps the CLI's code when the Host's key isn't trusted yet", async () => {
		mocks.invoke.mockRejectedValue({
			code: "backend_profiles_add_host_key_unknown",
			message: "no key is trusted for that SSH host",
		});
		await expect(
			setupDureBackend("ssh-vm", "build-box", () => {}),
		).resolves.toEqual({
			kind: "refused",
			code: "backend_profiles_add_host_key_unknown",
			message: "no key is trusted for that SSH host",
		});
	});
});

describe("removing a backend profile", () => {
	it("takes the profile out, with no release to tell, or keeps the CLI's refusal", async () => {
		mocks.invoke.mockResolvedValueOnce(null);
		await expect(removeDureBackendProfile("vm-1")).resolves.toEqual({
			kind: "done",
			version: null,
		});
		expect(mocks.invoke).toHaveBeenCalledWith("dure_backend_profile_remove", {
			profileId: "vm-1",
		});
		mocks.invoke.mockRejectedValueOnce({
			code: "backend_profiles_selection_not_found",
			message: "selected backend profile does not exist",
		});
		await expect(removeDureBackendProfile("vm-1")).resolves.toMatchObject({
			kind: "refused",
			code: "backend_profiles_selection_not_found",
		});
	});
});

describe("checking a Host before setting a backend up there", () => {
	it("reads the room the install needs and what is free, or why the host can't take it", async () => {
		mocks.invoke.mockResolvedValueOnce({
			neededBytes: 1060481024,
			freeBytes: 137763823616,
			stopsAtLogout: false,
			refusal: null,
		});
		await expect(checkDureBackendSetup("ssh-vm", "build-box")).resolves.toEqual({
			kind: "checked",
			neededBytes: 1060481024,
			freeBytes: 137763823616,
			stopsAtLogout: false,
			refusal: null,
		});
		expect(mocks.invoke).toHaveBeenCalledWith("dure_backend_setup_check", {
			hostId: "ssh-vm",
			profileId: "build-box",
		});

		mocks.invoke.mockResolvedValueOnce({
			neededBytes: null,
			freeBytes: -1,
			refusal: { code: "backend_install_host_is_mac", message: "Linux only" },
		});
		await expect(checkDureBackendSetup("ssh-vm", "build-box")).resolves.toEqual({
			kind: "checked",
			neededBytes: null,
			freeBytes: null,
			stopsAtLogout: false,
			refusal: { code: "backend_install_host_is_mac", message: "Linux only" },
		});
	});

	it("says agents stop at logout only when the check says so", async () => {
		const check = { neededBytes: 1060481024, freeBytes: null, refusal: null };
		mocks.invoke.mockResolvedValueOnce({ ...check, stopsAtLogout: true });
		await expect(checkDureBackendSetup("ssh-vm", "build-box")).resolves.toMatchObject({
			stopsAtLogout: true,
		});
		mocks.invoke.mockResolvedValueOnce({ ...check, stopsAtLogout: "yes" });
		await expect(checkDureBackendSetup("ssh-vm", "build-box")).resolves.toMatchObject({
			stopsAtLogout: false,
		});
	});

	it("keeps the CLI's code when the check couldn't run", async () => {
		mocks.invoke.mockRejectedValueOnce({
			code: "backend_profiles_add_host_key_unknown",
			message: "no key is trusted for that SSH host",
		});
		await expect(checkDureBackendSetup("ssh-vm", "build-box")).resolves.toEqual({
			kind: "refused",
			code: "backend_profiles_add_host_key_unknown",
			message: "no key is trusted for that SSH host",
		});
	});
});
