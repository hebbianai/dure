// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, renderHook, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DeviceList } from "@/components/settings/PairedDeviceList";
import { PhoneAnswersCorner } from "@/components/settings/PhoneAnswersCard";
import { usePhonesToAllow } from "@/components/settings/usePhonesToAllow";
import { t } from "@/lib/i18n";
import type { PairedDevice } from "@/lib/ipc/system";

const ipc = vi.hoisted(() => ({
	devices: vi.fn(async (): Promise<unknown[]> => []),
	allow: vi.fn(async (_deviceId: string) => undefined),
	revoke: vi.fn(async (..._removal: unknown[]) => undefined),
}));
vi.mock("@/lib/ipc/system", async (original) => ({
	...(await original<typeof import("@/lib/ipc/system")>()),
	hubDevices: ipc.devices,
	hubPhoneAllow: ipc.allow,
	hubDeviceRevoke: ipc.revoke,
}));

const NOW = 1_790_000_000_000;
const phone = (patch: Partial<PairedDevice> = {}): PairedDevice => ({
	device_id: "device_1",
	label: "Dev's phone",
	paired_at_ms: NOW - 2 * 60_000,
	answers_allowed: false,
	...patch,
});
const answered = vi.fn(async () => undefined);
const show = (waiting: PairedDevice[], hidden = false) =>
	render(<PhoneAnswersCorner waiting={waiting} hidden={hidden} onAnswered={answered} />);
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
		])
			expect(text).toContain(said);
		expect(text).not.toContain(t("settings.mobile.answers.pairedBefore"));
		cleanup();
		show([phone({ paired_at_ms: undefined })]);
		expect(screen.getByRole("region").textContent).toContain(
			t("settings.mobile.answers.pairedBefore"),
		);
	});

	it("takes no focus, puts Remove first, and no press that began while it was new", async () => {
		show([phone()]);
		expect(document.activeElement).toBe(document.body);
		expect(screen.getAllByRole("button").map((each) => each.textContent)).toEqual([
			t("settings.mobile.answers.remove"),
			t("settings.mobile.answers.allow"),
		]);
		await act(async () => press(button("settings.mobile.answers.allow")));
		expect(ipc.allow).not.toHaveBeenCalled();
		await pastTheHold();
		await act(async () => press(button("settings.mobile.answers.allow")));
		expect(ipc.allow.mock.calls).toEqual([["device_1"]]);
		expect(ipc.revoke).not.toHaveBeenCalled();
		expect(answered).toHaveBeenCalled();
	});

	it("removes the phone instead", async () => {
		show([phone()]);
		await pastTheHold();
		await act(async () => press(button("settings.mobile.answers.remove")));
		expect(ipc.revoke.mock.calls).toEqual([["device_1", "Dev's phone", []]]);
		expect(ipc.allow).not.toHaveBeenCalled();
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

	it("say so in Settings", () => {
		const waiting = t("settings.mobile.answers.waiting");
		const list = (device: PairedDevice) =>
			render(<DeviceList devices={[device]} onAdd={vi.fn()} onRevoke={vi.fn()} revoking={undefined} />);
		expect(list(phone()).container.textContent).toContain(waiting);
		cleanup();
		expect(list(phone({ answers_allowed: true })).container.textContent).not.toContain(waiting);
	});
});
