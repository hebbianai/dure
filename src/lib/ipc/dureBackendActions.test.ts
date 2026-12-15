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
	repinDureBackend,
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
