import { describe, expect, it } from "vitest";
import type { Removal } from "@/lib/ipc";
import { removalCopy } from "./removals";

const server = (name: string, gone = false) => ({ name, failure: `${name} is off`, gone });
const removal = (over: Partial<Removal> = {}): Removal => ({
	deviceId: "phone-1",
	label: "Pixel",
	cut: true,
	left: [],
	unsure: null,
	saved: true,
	...over,
});
const said = (over: Partial<Removal>) => {
	const { sentences, retry } = removalCopy(removal(over));
	const ids = sentences.map(({ id, servers }) =>
		[id.replace("settings.mobile.removals.", ""), ...(servers ?? [])].join(" "),
	);
	return { ids, retry };
};

describe("what a removal says", () => {
	/** Until the cut is saved the tries are what keeps the phone out, and "It stays
	 *  removed from this computer" isn't certain. */
	it("can be stopped only once it is saved here", () => {
		const stop = (over: Partial<Removal>) => removalCopy(removal(over)).stop;
		const left = [server("Build box")];
		expect(stop({ left })).toBe(true);
		expect(stop({ unsure: "No Hmux" })).toBe(true);
		expect(stop({ left, saved: false })).toBe(false);
		expect(stop({ left, cut: false })).toBe(false);
		expect(stop({})).toBe(false);
	});

	it("waits for the servers first, with nothing to press", () => {
		expect(said({})).toEqual({ ids: ["phone.asking"], retry: false });
		expect(removalCopy(removal())).toMatchObject({ details: undefined, attention: false });
	});

	/** The phone connection did not answer. */
	it("never says that it is removed here before it is", () => {
		expect(said({ cut: false })).toEqual({ ids: ["phone.notYet"], retry: false });
		expect(said({ cut: false, label: null }).ids).toEqual(["code.notYet"]);
		expect(removalCopy(removal({ cut: false })).attention).toBe(true);
	});

	it("names each server that may still let it in, with why", () => {
		const left = [server("Build box"), server("GPU server")];
		expect(said({ left })).toEqual({ ids: ["phone.left Build box GPU server"], retry: true });
		expect(said({ left, label: null }).ids).toEqual(["code.left Build box GPU server"]);
		expect(removalCopy(removal({ left })).details).toBe(
			"Build box: Build box is off\nGPU server: GPU server is off",
		);
	});

	/** Nothing Dure does reaches it any more. */
	it("never says it goes on with a server that is gone from Dure", () => {
		const left = [server("Build box", true)];
		expect(said({ left })).toEqual({ ids: ["phone.here", "gone Build box"], retry: false });
		expect(said({ left: [...left, server("GPU server")] })).toEqual({
			ids: ["phone.left GPU server", "gone Build box"],
			retry: true,
		});
		expect(removalCopy(removal({ left })).servers).toEqual(["Build box"]);
	});

	it("names unchecked connections separately from keys still to remove", () => {
		const connections = ["Build box"];
		expect(said({ connections })).toEqual({
			ids: ["phone.here", "connections Build box"],
			retry: false,
		});
		expect(removalCopy(removal({ connections })).stop).toBe(true);
		expect(said({ connections, left: [server("Lab")] })).toEqual({
			ids: ["phone.left Lab", "connections Build box"],
			retry: true,
		});
	});

	it("names the servers whose key went though they may have been turned on since", () => {
		const taken = ["Build box"];
		expect(said({ taken })).toEqual({
			ids: ["phone.here", "taken Build box"],
			retry: false,
		});
		// Nothing is left there, so it is only read and done.
		expect(removalCopy(removal({ taken }))).toMatchObject({
			stop: true,
			servers: [],
			more: false,
			attention: true,
		});
		expect(said({ taken, left: [server("Lab")] }).ids).toEqual(["phone.left Lab", "taken Build box"]);
	});

	it("says when the servers could not be checked, or the rest not saved", () => {
		expect(said({ unsure: "No Hmux" })).toEqual({ ids: ["phone.unsure"], retry: true });
		expect(said({ unsure: "No Hmux", left: [server("Build box")] }).ids).toEqual([
			"phone.left Build box",
			"unsureToo",
		]);
		expect(said({ saved: false, left: [server("Build box")] }).ids).toEqual([
			"phone.left Build box",
			"unsaved",
		]);
		expect(said({ saved: false }).ids).toEqual(["phone.here", "unsaved"]);
		expect(removalCopy(removal({ unsure: "No Hmux" })).more).toBe(true);
	});
});
