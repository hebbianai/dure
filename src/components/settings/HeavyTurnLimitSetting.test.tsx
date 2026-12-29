// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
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
		expect(screen.queryByRole("switch")).toBeNull();
		const codeSpan = screen.getByText("dure turn");
		expect(codeSpan.className).toContain("font-mono");
		expect(screen.getByText(t("settings.agents.heavyTurns.priorityNote"))).toBeTruthy();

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

		const priority = await screen.findByText(t("settings.agents.heavyTurns.priorityNote"));
		const busy = screen.getByText(t("settings.agents.heavyTurns.busyNote"));
		expect(priority.compareDocumentPosition(busy) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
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

	it("refreshes route authority automatically after a backend restart", async () => {
		const freshStatus: HeavyTurnStatus = {
			...baseStatus,
			routeAuthority: {
				...baseStatus.routeAuthority,
				backend: { id: "backend-1", generation: "gen-2" },
			},
		};
		const read = vi.fn().mockResolvedValueOnce(baseStatus).mockResolvedValueOnce(freshStatus);
		const configure = vi
			.fn()
			.mockRejectedValueOnce(
				new DureBackendRequestError("heavy_turn_backend_changed", "generation changed", {
					kind: "authority_changed",
				}),
			)
			.mockResolvedValueOnce({ ...freshStatus, configuredLimit: 3, limit: 3 });

		render(<HeavyTurnLimitSetting read={read} configure={configure} />);
		const limitRadio = await screen.findByRole("radio", {
			name: t("settings.agents.heavyTurns.limit"),
		});
		fireEvent.click(limitRadio);

		await waitFor(() => expect(configure).toHaveBeenLastCalledWith(3, freshStatus));
		expect(screen.queryByRole("alert")).toBeNull();
	});

	it("switches cleanly to Auto when clicking Auto while editing the number field and resets clamped drafts", async () => {
		const limitedStatus: HeavyTurnStatus = {
			...baseStatus,
			limit: 64,
			configuredLimit: 64,
		};
		const read = vi.fn().mockResolvedValue(limitedStatus);
		const configure = vi.fn().mockImplementation(async (limit: number | null, prev: HeavyTurnStatus) => ({
			...prev,
			limit: limit ?? prev.defaultLimit,
			configuredLimit: limit,
		}));

		render(<HeavyTurnLimitSetting read={read} configure={configure} />);
		const input = (await screen.findByRole("spinbutton")) as HTMLInputElement;
		const autoRadio = screen.getByRole("radio", {
			name: t("settings.agents.heavyTurns.autoCount", { count: 3 }),
		});

		// Clamping to the already-saved value resets the visible draft instead of sticking on "99".
		fireEvent.focus(input);
		fireEvent.change(input, { target: { value: "99" } });
		fireEvent.blur(input);
		expect(configure).not.toHaveBeenCalled();
		expect((screen.getByRole("spinbutton") as HTMLInputElement).value).toBe("64");

		// Clicking Auto while editing skips the abandoned draft commit and switches straight to Auto.
		const latestInput = screen.getByRole("spinbutton") as HTMLInputElement;
		fireEvent.focus(latestInput);
		fireEvent.change(latestInput, { target: { value: "12" } });
		fireEvent.mouseDown(autoRadio);
		fireEvent.blur(latestInput);
		fireEvent.click(autoRadio);

		await waitFor(() => expect(configure).toHaveBeenCalledTimes(1));
		expect(configure).toHaveBeenCalledWith(null, limitedStatus);
		await waitFor(() => expect(screen.queryByRole("spinbutton")).toBeNull());
	});
});
