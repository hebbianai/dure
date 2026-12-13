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

import { updateDureBackend } from "@/lib/ipc/dureBackendUpdate";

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
				name: "Dure_0.2.121_amd64.deb",
			});
			channel?.onmessage?.({ stage: "reboot" });
			channel?.onmessage?.("install");
			channel?.onmessage?.({ stage: "install" });
			return { version: "0.2.121", previousVersion: "0.2.116" };
		});
		const stages: unknown[] = [];
		await expect(
			updateDureBackend("vm-1", (stage) => stages.push(stage)),
		).resolves.toEqual({
			kind: "updated",
			version: "0.2.121",
			previousVersion: "0.2.116",
		});
		expect(stages).toEqual([
			{ stage: "download", name: "Dure_0.2.121_amd64.deb" },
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
