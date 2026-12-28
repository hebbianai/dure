// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { HeavyTurnStatus } from "@/lib/ipc/dureHeavyTurns";
import { t } from "@/lib/i18n";
import { HeavyTurnLimitSetting } from "./HeavyTurnLimitSetting";

const baseStatus: HeavyTurnStatus = {
	limit: 3,
	defaultLimit: 3,
	configuredLimit: null,
	hostBusy: false,
	loadLevel: "normal",
	routeAuthority: {
		schemaVersion: 1,
		profileId: "local",
		revision: "sha256:0000000000000000000000000000000000000000000000000000000000000001",
		backend: { id: "backend-1", generation: "gen-1" },
		target: { source: "local", hostId: "local" },
	},
};

afterEach(() => {
	cleanup();
});

describe("HeavyTurnLimitSetting", () => {
	it("shows Auto (N) without a number field until Limit is chosen, then saves and restores Auto", async () => {
		const read = vi.fn().mockResolvedValue(baseStatus);
		const configure = vi
			.fn()
			.mockImplementation(async (limit: number | null, prev: HeavyTurnStatus) => ({
				...prev,
				limit: limit ?? prev.defaultLimit,
				configuredLimit: limit,
			}));

		render(<HeavyTurnLimitSetting read={read} configure={configure} />);

		const autoRadio = await screen.findByRole("radio", {
			name: t("settings.agents.heavyTurns.autoCount", { count: 3 }),
		});
		const limitRadio = screen.getByRole("radio", {
			name: t("settings.agents.heavyTurns.limit"),
		});
		expect(autoRadio.getAttribute("aria-checked")).toBe("true");
		expect(screen.queryByRole("spinbutton")).toBeNull();

		fireEvent.click(limitRadio);
		await waitFor(() => expect(configure).toHaveBeenCalledWith(3, baseStatus));
		const input = await screen.findByRole("spinbutton");
		expect((input as HTMLInputElement).value).toBe("3");

		fireEvent.change(input, { target: { value: "5" } });
		fireEvent.blur(input);
		await waitFor(() => expect(configure).toHaveBeenLastCalledWith(5, expect.anything()));

		fireEvent.click(autoRadio);
		await waitFor(() => expect(configure).toHaveBeenLastCalledWith(null, expect.anything()));
		await waitFor(() => expect(screen.queryByRole("spinbutton")).toBeNull());
	});

	it("shows the busy note under Auto when host load is critical", async () => {
		const read = vi.fn().mockResolvedValue({ ...baseStatus, limit: 1, hostBusy: true, loadLevel: "critical" });
		render(<HeavyTurnLimitSetting read={read} configure={vi.fn()} />);

		expect(await screen.findByText(t("settings.agents.heavyTurns.busyNote"))).toBeTruthy();
	});

	it("stays hidden when the backend predates heavy_turn.v1", async () => {
		const read = vi.fn().mockResolvedValue(undefined);
		const { container } = render(<HeavyTurnLimitSetting read={read} configure={vi.fn()} />);
		await waitFor(() => expect(read).toHaveBeenCalled());
		expect(container.firstChild).toBeNull();
	});

	it("shows inline error and retry when updating the limit fails", async () => {
		const read = vi.fn().mockResolvedValue(baseStatus);
		const configure = vi
			.fn()
			.mockRejectedValueOnce(new Error("busy"))
			.mockResolvedValueOnce({ ...baseStatus, configuredLimit: 3, limit: 3 });

		render(<HeavyTurnLimitSetting read={read} configure={configure} />);
		const limitRadio = await screen.findByRole("radio", {
			name: t("settings.agents.heavyTurns.limit"),
		});
		fireEvent.click(limitRadio);

		expect(await screen.findByRole("alert")).toBeTruthy();
		fireEvent.click(screen.getByRole("button", { name: t("common.retry") }));
		await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
		expect(configure).toHaveBeenCalledTimes(2);
	});
});
