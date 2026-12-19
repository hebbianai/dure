// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { listOf, t } from "@/lib/i18n";
import type { Removal } from "@/lib/ipc";
import { StillBeingRemoved } from "./StillBeingRemoved";

const removal: Removal = {
	deviceId: "phone-1",
	label: "Pixel",
	cut: true,
	left: [
		{ name: "Build box", failure: "No route", gone: false },
		{ name: "GPU server", failure: "Timed out", gone: false },
	],
	unsure: null,
	saved: true,
};
const list = (over: Partial<Removal> = {}) => {
	const row = {
		removal: { ...removal, ...over },
		retry: vi.fn(async () => {}),
		stop: vi.fn(async () => {}),
	};
	render(<StillBeingRemoved rows={[row]} />);
	return row;
};
const button = (id: string, name = "Pixel") =>
	screen.queryByRole("button", { name: name ? `${t(id)}: ${name}` : t(id) });
const press = async (id: string, name?: string) => {
	fireEvent.click(button(id, name) as HTMLElement);
	await act(async () => {});
};

afterEach(cleanup);

describe("a phone that is still being removed", () => {
	it("names the servers and asks them again on Retry", async () => {
		const row = list();
		const text = screen.getByRole("alert").textContent;
		const servers = "Build box, GPU server";
		expect(text).toContain(t("settings.mobile.removals.phone.left", { servers }));
		let answer = () => {};
		row.retry.mockImplementation(() => new Promise<void>((done) => { answer = done; }));
		await press("common.retry");
		expect((button("common.retry") as HTMLButtonElement).disabled).toBe(true);
		expect((button("settings.mobile.removals.stopAsk") as HTMLButtonElement).disabled).toBe(true);
		await act(async () => answer());
		expect((button("common.retry") as HTMLButtonElement).disabled).toBe(false);
		expect(row.stop).not.toHaveBeenCalled();
	});

	it("stops only once the person said so", async () => {
		const row = list();
		await press("settings.mobile.removals.stopAsk");
		const servers = listOf(["Build box", "GPU server"]);
		expect(
			screen.getByText(t("settings.mobile.removals.phone.stopText", { servers })),
		).toBeTruthy();
		expect(row.stop).not.toHaveBeenCalled();
		await press("settings.mobile.removals.stop", "");
		expect(row.stop).toHaveBeenCalledTimes(1);
	});

	it("says in the question that there may be other servers", async () => {
		list({ unsure: "No Hmux" });
		await press("settings.mobile.removals.stopAsk");
		const servers = listOf(["Build box", "GPU server"]);
		expect(
			screen.getByText(t("settings.mobile.removals.phone.stopTextMore", { servers })),
		).toBeTruthy();
	});

	it("has nothing to press while it is not cut off here yet", () => {
		list({ cut: false, left: [] });
		expect(screen.getByRole("alert").textContent).toBe(
			t("settings.mobile.removals.phone.notYet"),
		);
		expect(screen.queryAllByRole("button")).toEqual([]);
	});

	it("offers only to try again while it is not saved", () => {
		list({ saved: false });
		expect(button("common.retry")).not.toBeNull();
		expect(button("settings.mobile.removals.stopAsk")).toBeNull();
		expect(screen.getByRole("alert").textContent).toContain(
			t("settings.mobile.removals.unsaved"),
		);
	});

	it("offers only to stop where every server left is gone from Dure", () => {
		list({ left: [{ name: "Build box", failure: "No profile", gone: true }] });
		expect(button("common.retry")).toBeNull();
		expect(button("settings.mobile.removals.stopAsk")).not.toBeNull();
		expect(screen.getByRole("alert").textContent).toContain("Build box");
	});

	it("says why it could not stop", async () => {
		const row = list();
		row.stop.mockRejectedValue("The disk is full");
		await press("settings.mobile.removals.stopAsk");
		await press("settings.mobile.removals.stop", "");
		expect(screen.getByText("The disk is full")).toBeTruthy();
	});
});
