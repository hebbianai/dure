// @vitest-environment jsdom
import {
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import type { QueuedStartLimitSnapshot } from "@/lib/ipc/dureAgentStartQueue";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { WorkingAgentsLimitSetting } from "./WorkingAgentsLimitSetting";

const baseSnapshot: QueuedStartLimitSnapshot = {
	room: {
		workingAgents: 2,
		maxWorking: 4,
		configuredMaxWorking: null,
		autoMaxWorking: 4,
		loadLevel: "normal",
		memoryLevel: "normal",
	},
	routeAuthority: testDureBackendRouteAuthority("local", "gen-1", "local"),
};

afterEach(() => {
	cleanup();
});

describe("WorkingAgentsLimitSetting", () => {
	it("shows Auto (N) with no New badge and no number field until Limit is chosen, then saves and restores Auto", async () => {
		const read = vi.fn().mockResolvedValue(baseSnapshot);
		const configure = vi.fn().mockImplementation(
			async (
				maxWorking: number | null,
				prev: QueuedStartLimitSnapshot,
			): Promise<QueuedStartLimitSnapshot> => ({
				...prev,
				room: {
					...prev.room,
					maxWorking: maxWorking ?? prev.room.autoMaxWorking,
					configuredMaxWorking: maxWorking,
				},
			}),
		);

		render(<WorkingAgentsLimitSetting read={read} configure={configure} />);

		const autoRadio = await screen.findByRole("radio", {
			name: t("settings.agents.workingLimit.autoCount", { count: 4 }),
		});
		const limitRadio = screen.getByRole("radio", {
			name: t("settings.agents.workingLimit.limit"),
		});
		expect(autoRadio.getAttribute("aria-checked")).toBe("true");
		expect(screen.queryByRole("spinbutton")).toBeNull();
		expect(screen.queryByText("New")).toBeNull();

		fireEvent.click(limitRadio);
		await waitFor(() =>
			expect(configure).toHaveBeenCalledWith(4, baseSnapshot),
		);
		const input = (await screen.findByRole("spinbutton")) as HTMLInputElement;
		expect(input.value).toBe("4");

		fireEvent.change(input, { target: { value: "6" } });
		fireEvent.blur(input);
		await waitFor(() =>
			expect(configure).toHaveBeenLastCalledWith(6, expect.anything()),
		);

		fireEvent.click(autoRadio);
		await waitFor(() =>
			expect(configure).toHaveBeenLastCalledWith(null, expect.anything()),
		);
		await waitFor(() => expect(screen.queryByRole("spinbutton")).toBeNull());
	});

	it("stays hidden when the backend predates agent_spawn.queue.v1", async () => {
		const read = vi.fn().mockResolvedValue(undefined);
		const { container } = render(
			<WorkingAgentsLimitSetting read={read} configure={vi.fn()} />,
		);
		await waitFor(() => expect(read).toHaveBeenCalled());
		expect(container.firstChild).toBeNull();
	});

	it("shows inline error and retry when saving fails and recovers on authority change", async () => {
		const freshSnapshot: QueuedStartLimitSnapshot = {
			...baseSnapshot,
			routeAuthority: testDureBackendRouteAuthority("local", "gen-2", "local"),
		};
		const read = vi
			.fn()
			.mockResolvedValueOnce(baseSnapshot)
			.mockResolvedValue(freshSnapshot);
		const configure = vi
			.fn()
			.mockRejectedValueOnce(
				new DureBackendRequestError(
					"agent_start_queue_backend_changed",
					"generation changed",
					{ kind: "authority_changed" },
				),
			)
			.mockRejectedValueOnce(new Error("busy"))
			.mockResolvedValueOnce({
				...freshSnapshot,
				room: { ...freshSnapshot.room, maxWorking: 4, configuredMaxWorking: 4 },
			});

		render(<WorkingAgentsLimitSetting read={read} configure={configure} />);
		const limitRadio = await screen.findByRole("radio", {
			name: t("settings.agents.workingLimit.limit"),
		});
		fireEvent.click(limitRadio);

		expect(await screen.findByRole("alert")).toBeTruthy();
		fireEvent.click(screen.getByRole("button", { name: t("common.retry") }));
		await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
	});
});
