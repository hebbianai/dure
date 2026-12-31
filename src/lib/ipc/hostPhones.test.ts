import { expect, it, vi } from "vitest";
import { serverPhoneCheck } from "@/lib/ipc/hostPhones";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

it("shares only the current read of this server's directly paired phones", async () => {
	const build = serverPhoneCheck("ssh-build");
	const test = serverPhoneCheck("ssh-test");
	const allowed = { connected: true, answers_allowed: true };
	invoke.mockResolvedValueOnce({ state: "on", devices: [{ connected: true }, allowed] });
	invoke.mockResolvedValueOnce({ state: "off" });
	expect(await Promise.all([build(), build(), test()])).toEqual([true, true, false]);
	expect(invoke.mock.calls).toEqual([
		["hub_host_phones", { profileId: "ssh-build" }],
		["hub_host_phones", { profileId: "ssh-test" }],
	]);

	invoke.mockRejectedValueOnce(new Error("unreachable"));
	expect(await build()).toBe(false);
	invoke.mockResolvedValueOnce({ state: "on", devices: [
		{ connected: false, answers_allowed: true },
		{ connected: true, answers_allowed: false },
		{ connected: true },
	] });
	expect(await build()).toBe(false);
	expect(invoke).toHaveBeenCalledTimes(4);
});
