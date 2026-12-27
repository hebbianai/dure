// @vitest-environment jsdom

import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { BriefToasts } from "@/components/Toaster";
import { dismissToast, showErrorToast, showToast } from "@/lib/toast";

const shown: number[] = [];
afterEach(() => {
	for (const id of shown.splice(0)) dismissToast(id);
	cleanup();
});

describe("a brief toast's action", () => {
	it("offers the report's one action, which runs once and closes the report", () => {
		const run = vi.fn();
		render(<BriefToasts className="" />);
		act(() => {
			shown.push(
				showErrorToast("The backend needs an update.", {
					action: { label: "Check for updates", run },
				}),
			);
		});
		fireEvent.click(screen.getByRole("button", { name: "Check for updates" }));
		expect(run).toHaveBeenCalledOnce();
		expect(screen.queryByText("The backend needs an update.")).toBeNull();
	});

	it("sets a report's file path to break only after a folder", () => {
		const path = "/Users/dev/integration-prototypes/warehouse-sync";
		render(<BriefToasts className="" />);
		act(() => {
			shown.push(showToast(`review started in ${path} now.`, { path }));
			shown.push(showToast("Copied", { path }));
		});
		const [report, other] = screen.getAllByRole("status");
		expect(report.textContent).toBe(`review started in ${path} now.`);
		expect(report.querySelector("code")?.textContent).toBe(path);
		expect(other.querySelector("code")).toBeNull();
	});

	it("puts the action below the text in a narrow column, and leaves the close beside it", () => {
		render(<BriefToasts className="" />);
		act(() => {
			shown.push(
				showErrorToast("The backend needs an update.", {
					action: { label: "Check for updates", run: () => {} },
				}),
			);
		});
		const notice = screen.getByRole("alert");
		expect(notice.closest(".\\@container\\/notices")).toBeTruthy();
		const wrapping = notice.querySelector(".\\@max-sm\\/notices\\:flex-wrap");
		expect(wrapping?.contains(screen.getByRole("button", { name: "Check for updates" }))).toBe(true);
		expect(wrapping?.textContent).toContain("The backend needs an update.");
		expect(screen.getAllByRole("button").filter((button) => !wrapping?.contains(button))).toHaveLength(1);
	});

	it("draws no action for a report without one", () => {
		render(<BriefToasts className="" />);
		act(() => {
			shown.push(showToast("Copied"));
		});
		expect(screen.getByText("Copied")).toBeTruthy();
		expect(screen.queryAllByRole("button")).toEqual([]);
	});
});
