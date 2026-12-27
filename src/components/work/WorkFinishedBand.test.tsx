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
import * as actions from "@/lib/work/workListActions";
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
	vi.restoreAllMocks();
	toastMocks.showErrorToast.mockReset();
});

describe("WorkFinishedBand", () => {
	it("counts the whole band and skips a turn and a message received during removal", async () => {
		const quiet = finishedRow("quiet");
		quiet.agent!.session = "live";
		const first = finishedRow("first");
		const history: WorkRow = {
			key: "local\ngone", waits: false,
			direct: {
				key: "gone", conversation: "dm", kind: "dm", source: { profile: "local" },
				with: [{ principal: "a", kind: "agent", agentId: "gone", here: false }],
				newest: { seq: 1, atMs: 1, author: "a", text: "Done", files: 0 },
				lastReadSeq: 1, unread: 0, notSent: false,
			},
		};
		const rows = [first, finishedRow("working"), finishedRow("message"), history, finishedRow("last")];
		const still = new Set(rows);
		const hide = vi.spyOn(actions, "changeWorkRow").mockResolvedValue();
		const remove = vi.fn(async (id: string) => {
			if (id === "first") {
				await Promise.resolve();
				still.delete(rows[1]);
				still.delete(rows[2]);
			}
		});
		const { rerender } = render(<WorkFinishedBand rows={[quiet]} rowNameOf={(row) => row.key} renderRow={() => null}
			stillFinished={() => true} removeAgent={remove} />);
		// A quiet agent that still runs folds, but nothing removes it.
		expect(screen.queryByRole("button", { name: t("work.list.finished.cleanUpLabel") })).toBeNull();
		rerender(<WorkFinishedBand rows={[quiet, ...rows]} rowNameOf={(row) => row.key} renderRow={() => null}
			stillFinished={(row) => still.has(row)} removeAgent={remove} />);
		expect(screen.getByRole("button", { name: `${t("work.list.finished.label")}6` })).toBeTruthy();
		fireEvent.click(screen.getByRole("button", { name: t("work.list.finished.cleanUpLabel") }));
		expect(screen.getByRole("dialog").textContent).toContain(t("work.list.finished.confirmWithHistory", { count: 5 }));
		fireEvent.click(screen.getByRole("button", { name: t("work.list.finished.confirmAction") }));
		await waitFor(() => expect(remove).toHaveBeenCalledWith("last"));
		expect(remove.mock.calls).toEqual([["first"], ["last"]]);
		expect(hide).toHaveBeenCalledWith(history, { operation: "hide" });
	});

	it("starts folded with a count badge and reveals finished rows when expanded", () => {
		const rows = [finishedRow("a1", "Alpha"), finishedRow("a2", "Beta")];
		render(
			<WorkFinishedBand
				rows={rows}
				rowNameOf={(row) => row.agent?.app.name ?? row.key}
				renderRow={(row) => <li key={row.key}>{row.agent?.app.name}</li>}
				removeAgent={vi.fn(async () => {})}
				stillFinished={() => true}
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
				stillFinished={() => true}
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

	it("reports a list update failure when removal succeeded but hiding history failed", async () => {
		const row = finishedRow("removed");
		row.direct = {
			key: "removed", conversation: "dm", kind: "dm", source: { profile: "local" },
			with: [{ principal: "a", kind: "agent", agentId: "removed" }],
			newest: { seq: 1, atMs: 1, author: "a", text: "Done", files: 0 },
			lastReadSeq: 1, unread: 0, notSent: false,
		};
		const remove = vi.fn(async () => {});
		vi.spyOn(actions, "changeWorkRow").mockRejectedValue(new Error("storage unavailable"));
		render(<WorkFinishedBand rows={[row]} rowNameOf={(item) => item.key} renderRow={() => null}
			stillFinished={() => true} removeAgent={remove} />);
		fireEvent.click(screen.getByRole("button", { name: t("work.list.finished.cleanUpLabel") }));
		fireEvent.click(screen.getByRole("button", { name: t("work.list.finished.confirmAction") }));
		await waitFor(() => expect(toastMocks.showErrorToast).toHaveBeenCalledTimes(1));
		expect(remove).toHaveBeenCalledWith("removed");
		expect(toastMocks.showErrorToast).toHaveBeenCalledWith(t("work.row.saveFailed"));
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
				stillFinished={() => true}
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
