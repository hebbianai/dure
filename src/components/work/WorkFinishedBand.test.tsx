// @vitest-environment jsdom

import {
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { WorkFinishedBand } from "@/components/work/WorkFinishedBand";
import { t } from "@/lib/i18n";
import { agentFixture } from "@/test/agentFixtures";

const toastMocks = vi.hoisted(() => ({
	showErrorToast: vi.fn(),
}));
vi.mock("@/lib/toast", () => ({
	showErrorToast: toastMocks.showErrorToast,
}));

function finishedRow(id: string, name = id): WorkRow {
	return {
		key: `local\n${id}`,
		waits: false,
		agent: {
			id,
			profile: "local",
			managed: false,
			leads: false,
			needsPerson: false,
			session: "ended",
			app: agentFixture({ id, name }),
		},
	};
}

afterEach(() => {
	cleanup();
	toastMocks.showErrorToast.mockReset();
});

describe("WorkFinishedBand", () => {
	it("starts folded with a count badge and reveals finished rows when expanded", () => {
		const rows = [finishedRow("a1", "Alpha"), finishedRow("a2", "Beta")];
		render(
			<WorkFinishedBand
				rows={rows}
				rowNameOf={(row) => row.agent?.app.name ?? row.key}
				renderRow={(row) => <li key={row.key}>{row.agent?.app.name}</li>}
				removeAgent={vi.fn(async () => {})}
			/>,
		);

		const toggle = screen.getByRole("button", {
			name: new RegExp(t("work.list.finished.label")),
		});
		expect(toggle.getAttribute("aria-expanded")).toBe("false");
		expect(toggle.textContent).toContain("2");
		expect(screen.queryByText("Alpha")).toBeNull();

		fireEvent.click(toggle);
		expect(toggle.getAttribute("aria-expanded")).toBe("true");
		expect(screen.getByText("Alpha")).toBeTruthy();
		expect(screen.getByText("Beta")).toBeTruthy();
	});

	it("opens a confirmation dialog preserving worktrees/history and removes all finished agents", async () => {
		const removeAgent = vi.fn(async () => {});
		const rows = [finishedRow("a1", "Alpha"), finishedRow("a2", "Beta")];
		render(
			<WorkFinishedBand
				rows={rows}
				rowNameOf={(row) => row.agent?.app.name ?? row.key}
				renderRow={(row) => <li key={row.key}>{row.agent?.app.name}</li>}
				removeAgent={removeAgent}
			/>,
		);

		fireEvent.click(
			screen.getByRole("button", { name: t("work.list.finished.cleanUpLabel") }),
		);
		expect(screen.getByText(t("work.list.finished.confirmTitle"))).toBeTruthy();
		expect(
			screen.getByText(
				t("work.list.finished.confirmDescription", { count: 2 }),
			),
		).toBeTruthy();
		expect(screen.getByText("Alpha")).toBeTruthy();
		expect(screen.getByText("Beta")).toBeTruthy();

		fireEvent.click(
			screen.getByRole("button", { name: t("work.list.finished.confirmAction") }),
		);
		await waitFor(() => {
			expect(removeAgent).toHaveBeenCalledTimes(2);
		});
		expect(removeAgent).toHaveBeenNthCalledWith(1, "a1");
		expect(removeAgent).toHaveBeenNthCalledWith(2, "a2");
		expect(toastMocks.showErrorToast).not.toHaveBeenCalled();
	});

	it("reports partial failures without stopping cleanup of the remaining finished agents", async () => {
		const removeAgent = vi.fn(async (id: string) => {
			if (id === "a1") throw new Error("remove failed");
		});
		const rows = [finishedRow("a1", "Alpha"), finishedRow("a2", "Beta")];
		render(
			<WorkFinishedBand
				rows={rows}
				rowNameOf={(row) => row.agent?.app.name ?? row.key}
				renderRow={(row) => <li key={row.key}>{row.agent?.app.name}</li>}
				removeAgent={removeAgent}
			/>,
		);

		fireEvent.click(
			screen.getByRole("button", { name: t("work.list.finished.cleanUpLabel") }),
		);
		fireEvent.click(
			screen.getByRole("button", { name: t("work.list.finished.confirmAction") }),
		);
		await waitFor(() => {
			expect(removeAgent).toHaveBeenCalledTimes(2);
		});
		expect(toastMocks.showErrorToast).toHaveBeenCalledWith(
			t("work.list.finished.cleanUpPartialFailed", { failed: 1, total: 2 }),
		);
	});
});
