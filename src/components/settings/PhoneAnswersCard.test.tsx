// @vitest-environment jsdom
import { readdirSync, readFileSync } from "node:fs";
import { act, cleanup, fireEvent, render, renderHook, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DeviceList, DeviceRow } from "@/components/settings/PairedDeviceList";
import { PhoneAnswersCorner } from "@/components/settings/PhoneAnswersCard";
import { usePhonesToAllow } from "@/components/settings/usePhonesToAllow";
import { t } from "@/lib/i18n";
import type { PairedDevice } from "@/lib/ipc/system";
import { askAboutPhone, onCloseSettings, type PhoneToAllow } from "@/lib/settings/settingsBus";

const ipc = vi.hoisted(() => ({
	devices: vi.fn(async (): Promise<unknown[]> => []),
	answer: vi.fn(async (_deviceId: string, _allow: boolean) => undefined),
	answerOnServer: vi.fn(
		async (_profileId: string, _deviceId: string, _allow: boolean, _replace: boolean) => undefined,
	),
	toast: vi.fn(),
}));
vi.mock("@/lib/toast", async (original) => ({
	...(await original<typeof import("@/lib/toast")>()),
	showErrorToast: ipc.toast,
}));
vi.mock("@/lib/ipc/hostPhones", async (original) => ({
	...(await original<typeof import("@/lib/ipc/hostPhones")>()),
	hubHostPhoneAnswers: ipc.answerOnServer,
}));
vi.mock("@/lib/ipc/system", async (original) => ({
	...(await original<typeof import("@/lib/ipc/system")>()),
	hubDevices: ipc.devices,
	hubPhoneAnswers: ipc.answer,
}));

const NOW = 1_790_000_000_000;
const phone = (patch: Partial<PairedDevice> = {}): PairedDevice => ({
	device_id: "device_1",
	label: "Dev's phone",
	paired_at_ms: NOW - 2 * 60_000,
	answers_allowed: false,
	drawn_here: true,
	...patch,
});
const answered = vi.fn(async (_phone: PhoneToAllow) => undefined);
const failed = vi.fn(async (_phone: PhoneToAllow) => undefined);
const onServer = (patch: Partial<PairedDevice> = {}): PhoneToAllow => ({
	...phone(patch),
	server: { profileId: "profile-1", name: "build-box" },
});
const show = (waiting: PhoneToAllow[], hidden = false) =>
	render(
		<PhoneAnswersCorner waiting={waiting} hidden={hidden} onAnswered={answered} onFailed={failed} />,
	);
const button = (key: string) =>
	within(screen.getByRole("region")).getByRole("button", { name: t(key) });
const press = (target: HTMLElement) => {
	fireEvent.pointerDown(target);
	fireEvent.click(target, { detail: 1 });
};
const pastTheHold = () => act(() => vi.advanceTimersByTimeAsync(600));

beforeEach(() => {
	vi.useFakeTimers({ now: NOW });
	vi.clearAllMocks();
});
afterEach(() => {
	cleanup();
	vi.useRealTimers();
});

describe("the card that asks whether a phone may answer", () => {
	it("names the phone, when it was paired and what it could do", () => {
		show([phone(), phone({ device_id: "device_2" })]);
		const text = screen.getByRole("region").textContent ?? "";
		for (const said of [
			t("settings.mobile.answers.title", { phone: "Dev's phone" }),
			t("settings.mobile.answers.effect"),
			t("settings.mobile.answers.more", { count: 1 }),
			t("settings.mobile.answers.drawnHere"),
		])
			expect(text).toContain(said);
		expect(text).not.toContain(t("settings.mobile.answers.pairedBefore"));
		cleanup();
		show([phone({ paired_at_ms: undefined })]);
		expect(screen.getByRole("region").textContent).toContain(
			t("settings.mobile.answers.pairedBefore"),
		);
	});

	it("warns about a phone whose code this app didn't draw", () => {
		show([phone()]);
		const own = t("settings.mobile.answers.unknownOrigin");
		expect(screen.getByRole("region").textContent).not.toContain(own);
		cleanup();
		show([phone({ drawn_here: false })]);
		const text = screen.getByRole("region").textContent;
		expect(text).toContain(t("settings.mobile.answers.elsewhere"));
		expect(text).not.toContain(t("settings.mobile.answers.drawnHere"));
		cleanup();
		// Paired before Dure kept any of it.
		show([phone({ drawn_here: false, paired_at_ms: undefined })]);
		expect(screen.getByRole("region").textContent).toContain(own);
	});

	it("takes no Enter or Space that began while it was new", async () => {
		show([phone()]);
		const allow = button("settings.mobile.answers.allow");
		for (const key of ["Enter", " "]) {
			fireEvent.keyDown(allow, { key });
			await act(async () => fireEvent.click(allow, { detail: 0 }));
		}
		// Held down until the card has stood a while, it is still that press.
		fireEvent.keyDown(allow, { key: "Enter" });
		await pastTheHold();
		await act(async () => fireEvent.click(allow, { detail: 0 }));
		expect(ipc.answer).not.toHaveBeenCalled();
		fireEvent.keyDown(allow, { key: "Enter" });
		await act(async () => fireEvent.click(allow, { detail: 0 }));
		expect(ipc.answer.mock.calls).toEqual([["device_1", true]]);
	});

	it("takes no focus, puts Don't allow first, and no press that began while it was new", async () => {
		show([phone()]);
		expect(document.activeElement).toBe(document.body);
		expect(screen.getAllByRole("button").map((each) => each.textContent)).toEqual([
			t("settings.mobile.answers.decline"),
			t("settings.mobile.answers.allow"),
		]);
		await act(async () => press(button("settings.mobile.answers.allow")));
		expect(ipc.answer).not.toHaveBeenCalled();
		await pastTheHold();
		await act(async () => press(button("settings.mobile.answers.allow")));
		expect(ipc.answer.mock.calls).toEqual([["device_1", true]]);
		expect(answered).toHaveBeenCalled();
	});

	it("only says no with Don't allow, and reads the phones again when that fails", async () => {
		show([phone()]);
		await pastTheHold();
		ipc.answer.mockRejectedValueOnce(new Error("gone"));
		await act(async () => press(button("settings.mobile.answers.decline")));
		expect(failed).toHaveBeenCalledOnce();
		expect(answered).not.toHaveBeenCalled();
		await act(async () => press(button("settings.mobile.answers.decline")));
		expect(ipc.answer.mock.calls).toEqual([
			["device_1", false],
			["device_1", false],
		]);
		expect(answered.mock.calls).toEqual([[phone()]]);
	});

	it("names the server a phone is paired with, and answers there", async () => {
		show([onServer()]);
		expect(screen.getByRole("region").textContent).toContain(
			t("settings.mobile.answers.titleOnServer", { phone: "Dev's phone", server: "build-box" }),
		);
		await pastTheHold();
		await act(async () => press(button("settings.mobile.answers.allow")));
		expect(ipc.answerOnServer.mock.calls).toEqual([["profile-1", "device_1", true, false]]);
		expect(ipc.answer).not.toHaveBeenCalled();
		expect(answered.mock.calls).toEqual([[onServer()]]);
	});

	it("asks before it replaces another computer's app on the server", async () => {
		const taken = { code: "phone_answers_other_app", message: "" };
		ipc.answerOnServer.mockRejectedValueOnce(taken);
		show([onServer()]);
		await pastTheHold();
		const allow = button("settings.mobile.answers.allow");
		allow.focus();
		await act(async () => press(allow));
		expect(screen.getByRole("region").textContent).toContain(
			t("settings.mobile.answers.otherAppReplace", { server: "build-box" }),
		);
		expect(document.activeElement).toBe(document.body);
		expect(screen.getAllByRole("button").map((each) => each.textContent)).toEqual([
			t("common.cancel"),
			t("settings.mobile.answers.replace"),
		]);
		const replace = button("settings.mobile.answers.replace");
		await act(async () => press(replace));
		fireEvent.keyDown(replace, { key: "Enter" });
		await act(async () => fireEvent.click(replace, { detail: 0 }));
		expect(ipc.answerOnServer).toHaveBeenCalledOnce();
		await pastTheHold();
		await act(async () => press(replace));
		expect(ipc.answerOnServer.mock.lastCall).toEqual(["profile-1", "device_1", true, true]);
		expect(answered).toHaveBeenCalledOnce();
	});

	it("replaces nothing with Cancel, and for Don't allow only says where to answer", async () => {
		const taken = { code: "phone_answers_other_app", message: "" };
		ipc.answerOnServer.mockRejectedValue(taken);
		show([onServer()]);
		await pastTheHold();
		await act(async () => press(button("settings.mobile.answers.decline")));
		expect(ipc.toast.mock.calls).toEqual([
			[t("settings.mobile.answers.otherApp", { server: "build-box" })],
		]);
		await act(async () => press(button("settings.mobile.answers.allow")));
		await pastTheHold();
		await act(async () => press(button("common.cancel")));
		expect(failed.mock.calls).toEqual([[onServer()], [onServer()]]);
		expect(ipc.answerOnServer.mock.calls.map((call) => call[3])).toEqual([false, false]);
		ipc.answerOnServer.mockReset();
	});

	it("fills Allow only for a phone this app paired", () => {
		const variant = () =>
			button("settings.mobile.answers.allow").getAttribute("data-variant");
		show([phone()]);
		expect(variant()).toBe("default");
		cleanup();
		show([phone({ drawn_here: false })]);
		expect(variant()).toBe("outline");
	});

	it("leaves the corner while it is hidden", () => {
		show([phone()], true);
		expect(screen.queryByRole("region")).toBeNull();
	});
});

describe("the phones that wait", () => {
	it("are those the hub says are not allowed, read again while the window asks", async () => {
		const older = phone({ device_id: "device_old", answers_allowed: undefined });
		ipc.devices.mockResolvedValue([older, phone({ answers_allowed: true })]);
		const { result, rerender } = renderHook(({ asking }) => usePhonesToAllow(asking), {
			initialProps: { asking: true },
		});
		await act(() => vi.advanceTimersByTimeAsync(0));
		expect(result.current.phones).toEqual([]);
		ipc.devices.mockResolvedValue([phone()]);
		await act(() => vi.advanceTimersByTimeAsync(20_000));
		expect(result.current.phones).toEqual([phone()]);
		ipc.devices.mockRejectedValue(new Error("not ready"));
		await act(() => vi.advanceTimersByTimeAsync(20_000));
		expect(result.current.phones).toEqual([phone()]);
		rerender({ asking: false });
		expect(result.current.phones).toEqual([]);
	});

	it("leave out one the person said no to, until they ask for its card in Settings", async () => {
		const declined = phone({ answers_declined: true });
		const other = phone({ device_id: "device_2" });
		ipc.devices.mockResolvedValue([other, declined]);
		const { result } = renderHook(() => usePhonesToAllow(true));
		await act(() => vi.advanceTimersByTimeAsync(0));
		expect(result.current.phones).toEqual([other]);
		const closed = vi.fn();
		const stop = onCloseSettings(closed);
		render(<DeviceList devices={[declined]} onAdd={vi.fn()} onRevoke={vi.fn()} revoking={undefined} />);
		await act(async () => {
			fireEvent.click(screen.getByRole("button", { name: t("settings.mobile.answers.ask") }));
		});
		stop();
		expect(closed).toHaveBeenCalledOnce();
		expect(result.current.phones).toEqual([declined, other]);
		expect(ipc.answer).not.toHaveBeenCalled();
		await act(() => result.current.answered(phone()));
		expect(result.current.phones).toEqual([other]);
	});

	it("take an answered one off at once, and keep the card another was asked for", async () => {
		const declined = phone({ device_id: "device_2", answers_declined: true });
		ipc.devices.mockResolvedValue([phone(), declined]);
		const { result } = renderHook(() => usePhonesToAllow(true));
		await act(() => vi.advanceTimersByTimeAsync(0));
		await act(async () => askAboutPhone(declined));
		expect(result.current.phones).toEqual([declined, phone()]);
		ipc.devices.mockRejectedValue(new Error("not ready"));
		await act(() => result.current.answered(phone()));
		expect(result.current.phones).toEqual([declined]);
	});

	it("take in a server's phone once its row in Settings asks, until it is answered", async () => {
		ipc.devices.mockResolvedValue([phone()]);
		const { result } = renderHook(() => usePhonesToAllow(true));
		await act(() => vi.advanceTimersByTimeAsync(0));
		const { server, ...device } = onServer({ device_id: "device_9", answers_declined: true });
		const row = <DeviceRow device={device} server={server} remove={undefined} removing={undefined} />;
		for (const outcome of ["answered", "failed"] as const) {
			const { unmount } = render(row);
			await act(async () => {
				fireEvent.click(screen.getByRole("button", { name: t("settings.mobile.answers.ask") }));
			});
			unmount();
			expect(result.current.phones).toEqual([{ ...device, server }, phone()]);
			const [asked] = result.current.phones;
			// Of a phone the card no longer asks about.
			await act(async () => result.current[outcome](onServer()));
			expect(result.current.phones[0]).toBe(asked);
			// Its row was pressed again while the server took its time.
			await act(async () => askAboutPhone({ ...device, server }));
			await act(async () => result.current[outcome](asked));
			expect(result.current.phones).toEqual([phone()]);
		}
	});

	it("say so in Settings", () => {
		const waiting = t("settings.mobile.answers.waiting");
		const list = (device: PairedDevice) =>
			render(<DeviceList devices={[device]} onAdd={vi.fn()} onRevoke={vi.fn()} revoking={undefined} />);
		expect(list(phone()).container.textContent).toContain(waiting);
		cleanup();
		expect(list(phone({ answers_allowed: true })).container.textContent).not.toContain(waiting);
	});
});

/** `app_pane_act` runs the actions a pane declares. */
it("only the card's source gives the answer, and it declares no pane action", () => {
	const files = readdirSync("src", { recursive: true, encoding: "utf8" })
		.map((file) => `src/${file.replace(/\\/g, "/")}`)
		.filter((file) => /\.tsx?$/.test(file) && !/\.test\./.test(file));
	const naming = (what: string) =>
		files.filter((file) => readFileSync(file, "utf8").includes(what));
	const card = "src/components/settings/PhoneAnswersCard.tsx";
	expect(naming("hubPhoneAnswers(")).toEqual([card]);
	expect(naming("hub_phone_answers")).toEqual(["src/lib/ipc/system.ts"]);
	expect(naming("hubHostPhoneAnswers(")).toEqual([card]);
	expect(naming("hub_host_phone_answers")).toEqual(["src/lib/ipc/hostPhones.ts"]);
	expect(readFileSync(card, "utf8")).not.toMatch(/paneAction/i);
});
