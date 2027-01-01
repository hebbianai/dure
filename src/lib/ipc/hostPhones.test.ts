import { expect, it, vi } from "vitest";
import { hubHostPhoneAnswers, hubHostPhoneRemove, serverPhoneCheck } from "@/lib/ipc/hostPhones";

const { invoke, onHubRemovals } = vi.hoisted(() => ({ invoke: vi.fn(), onHubRemovals: vi.fn() }));
vi.mock("@/lib/ipc/system", () => ({ onHubRemovals }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

it("shares a server's phone check and ignores an older reply after a permission change", async () => {
	const unlisten = vi.fn();
	onHubRemovals.mockResolvedValue(unlisten);
	const build = serverPhoneCheck("ssh-build");
	const test = serverPhoneCheck("ssh-test");
	const allowed = { state: "on", devices: [{ connected: true, answers_allowed: true }] };
	const first = vi.fn();
	const second = vi.fn();
	const other = vi.fn();
	let reply!: (value: unknown) => void;
	const pending = new Promise((resolve) => { reply = resolve; });
	invoke.mockReturnValueOnce(pending).mockResolvedValueOnce({ state: "off" });
	const stop = build(first);
	const leave = build(second);
	const done = test(other);
	expect(invoke.mock.calls).toEqual([
		["hub_host_phones", { profileId: "ssh-build" }],
		["hub_host_phones", { profileId: "ssh-test" }],
	]);

	invoke.mockResolvedValueOnce(true).mockResolvedValueOnce({ state: "on", devices: [
		{ connected: false, answers_allowed: true },
		{ connected: true, answers_allowed: false },
		{ connected: true },
	] });
	await hubHostPhoneRemove("ssh-build", "phone");
	reply(allowed);
	await pending;
	expect(first.mock.calls).toEqual([[false]]);
	expect(second.mock.calls).toEqual([[false]]);
	leave();

	for (const phone of [allowed.devices[0], { redeemed: { connected: true }, answers_allowed: true }]) {
		invoke.mockResolvedValueOnce(undefined).mockResolvedValueOnce({ state: "on", devices: [phone] });
		await hubHostPhoneAnswers("ssh-build", "phone", true, false);
		expect(first).toHaveBeenLastCalledWith(true);
	}
	invoke.mockResolvedValueOnce(true).mockRejectedValueOnce(new Error("unreachable"));
	await hubHostPhoneRemove("ssh-build", "phone");
	expect(first.mock.calls).toEqual([[false], [true], [true], [false]]);
	expect(second).toHaveBeenCalledOnce();
	expect(other.mock.calls).toEqual([[false]]);
	done();
	invoke.mockResolvedValueOnce(allowed);
	const changed = onHubRemovals.mock.calls[0]![0];
	changed();
	await vi.waitFor(() => expect(first).toHaveBeenLastCalledWith(true));
	invoke.mockResolvedValueOnce({ state: "on", devices: [] });
	changed();
	await vi.waitFor(() => expect(first).toHaveBeenLastCalledWith(false));
	stop();
	await vi.waitFor(() => expect(unlisten).toHaveBeenCalledTimes(2));
});
