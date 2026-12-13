// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createTeamSpaceSource, type TeamSpaceStatus } from "@/lib/team/teamSpaceSource";

const OFF: TeamSpaceStatus = { offered: true, link: false, hosted: 0 };
const ON: TeamSpaceStatus = { offered: true, link: true, hosted: 0 };

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

function backend(first: TeamSpaceStatus | undefined) {
	let said = first;
	let changed: (news: { off: boolean }) => void = () => {};
	const reads: ((answer?: TeamSpaceStatus) => void)[] = [];
	let held = false;
	const unlisten = vi.fn();
	const read = vi.fn(() =>
		held
			? new Promise<TeamSpaceStatus | undefined>((answer) => reads.push((late) => answer(late)))
			: Promise.resolve(said),
	);
	const turn = vi.fn(async (on: boolean) => {
		said = on ? ON : OFF;
		return { taken: true } as const;
	});
	const source = createTeamSpaceSource({
		read,
		turn,
		onChange: async (listener) => {
			changed = listener;
			return unlisten;
		},
	});
	return {
		source,
		read,
		turn,
		unlisten,
		reads,
		hold: (on: boolean) => {
			held = on;
		},
		says(next: TeamSpaceStatus | undefined) {
			said = next;
		},
		changed: (news = { off: false }) => changed(news),
	};
}
const settled = () => vi.advanceTimersByTimeAsync(0);

describe("the team space's one answer", () => {
	it("is asked once, and again only when the switch was turned", async () => {
		const { source, read, says, changed } = backend(OFF);
		const told = vi.fn();
		source.subscribe(told);
		const stop = source.start();
		await settled();
		expect(source.getSnapshot()).toEqual(OFF);
		window.dispatchEvent(new Event("focus"));
		await vi.advanceTimersByTimeAsync(120_000);
		expect(read).toHaveBeenCalledTimes(1);
		says(ON);
		changed();
		await settled();
		expect(source.getSnapshot()).toEqual(ON);
		expect(told).toHaveBeenCalledTimes(2);
		stop();
	});

	it("keeps what the hub said while it can't say, and asks until it can", async () => {
		const { source, read, says, changed } = backend(ON);
		const stop = source.start();
		await settled();
		says(undefined);
		changed();
		await settled();
		expect(source.getSnapshot()).toEqual(ON);
		await vi.advanceTimersByTimeAsync(3_000);
		expect(read).toHaveBeenCalledTimes(3);
		says(OFF);
		await vi.advanceTimersByTimeAsync(6_000);
		expect(source.getSnapshot()).toEqual(OFF);
		stop();
	});

	it("lets go of an answer from before the switch was turned", async () => {
		const { source, reads, hold, changed } = backend(ON);
		hold(true);
		const stop = source.start();
		await settled();
		changed();
		expect(reads).toHaveLength(2);
		reads[1](OFF);
		await settled();
		reads[0](ON);
		await settled();
		expect(source.getSnapshot()).toEqual(OFF);
		stop();
	});

	it("is off as soon as it hears so, however long the rest takes to read", async () => {
		const { source, reads, hold, changed } = backend({ ...ON, hosted: 1 });
		const stop = source.start();
		await settled();
		hold(true);
		changed({ off: true });
		expect(source.getSnapshot()).toEqual({ ...OFF, hosted: 1 });
		// A hub that can't say leaves it so.
		reads[0]();
		await settled();
		expect(source.getSnapshot()).toEqual({ ...OFF, hosted: 1 });
		// And what is read after it stands, as when it was turned on again.
		await vi.advanceTimersByTimeAsync(3_000);
		reads[1](ON);
		await settled();
		expect(source.getSnapshot()).toEqual(ON);
		stop();
	});

	it("is on only once the rest was read", async () => {
		const { source, reads, hold, changed } = backend(OFF);
		const stop = source.start();
		await settled();
		hold(true);
		changed({ off: false });
		expect(source.getSnapshot()).toEqual(OFF);
		reads[0](ON);
		await settled();
		expect(source.getSnapshot()).toEqual(ON);
		stop();
	});

	it("reads what stands after a turn, taken or refused", async () => {
		const { source, turn } = backend(OFF);
		const stop = source.start();
		await settled();
		expect(await source.turn(true)).toEqual({ taken: true });
		await settled();
		expect(source.getSnapshot()).toEqual(ON);
		turn.mockResolvedValueOnce({ taken: false, notice: { reason: "hosting.off" } } as never);
		expect(await source.turn(false)).toMatchObject({ taken: false });
		await settled();
		expect(source.getSnapshot()).toEqual(ON);
		stop();
	});

	it("says what was turned at once, and why not only with how it stands", async () => {
		const { source, turn, reads, hold } = backend(OFF);
		const stop = source.start();
		await settled();
		hold(true);
		expect(await source.turn(true)).toEqual({ taken: true });
		expect(source.getSnapshot()?.link).toBe(true);
		reads[0](ON);
		await settled();

		// Turned off all the same, which it says only when it is asked.
		turn.mockResolvedValueOnce({ taken: false, notice: { reason: "hosting.switch_off" } } as never);
		const refused = vi.fn();
		void source.turn(false).then(refused);
		await settled();
		expect(refused).not.toHaveBeenCalled();
		reads[1](OFF);
		await settled();
		expect(refused).toHaveBeenCalledTimes(1);
		expect(source.getSnapshot()).toEqual(OFF);
		stop();
	});

	it("waits for the newest reading, also when news of the switch comes after the refusal", async () => {
		const { source, turn, reads, hold, changed } = backend(ON);
		const stop = source.start();
		await settled();
		hold(true);
		// Turned off all the same: only its answer was lost.
		turn.mockResolvedValueOnce({ taken: false, notice: { reason: "hosting.switch" } } as never);
		const outcome = vi.fn();
		void source.turn(false).then(outcome);
		await settled();
		changed();
		reads[0](ON);
		await settled();
		expect(outcome).not.toHaveBeenCalled();
		reads[1](OFF);
		await settled();
		expect(outcome).toHaveBeenCalledWith({ taken: true });
		stop();
	});

	it("takes no refusal back by news alone, while the hub can't say how it stands", async () => {
		const { source, turn, says, changed } = backend(ON);
		const stop = source.start();
		await settled();
		turn.mockImplementationOnce(async () => {
			// Late news of an earlier off, and a hub that gives no answer now.
			says(undefined);
			changed({ off: true });
			return { taken: false, notice: { reason: "hosting.switch" } } as never;
		});
		expect(await source.turn(false)).toEqual({ taken: false, notice: { reason: "hosting.switch" } });
		stop();
	});

	it("is off at once by a refusal that says so: an off that wasn't saved", async () => {
		const { source, turn, says } = backend(ON);
		const stop = source.start();
		await settled();
		const refused = { taken: false, notice: { reason: "hosting.switch_off" } } as never;
		turn.mockImplementationOnce(async () => {
			// No news of it came, and the hub can't say how it stands.
			says(undefined);
			return refused;
		});
		expect(await source.turn(false)).toEqual(refused);
		expect(source.getSnapshot()).toEqual(OFF);
		stop();
	});

	it("takes no refusal back for how it stood already", async () => {
		// Off, and not saved: what is asked for again is to save it.
		const { source, turn } = backend(OFF);
		const stop = source.start();
		await settled();
		const refused = { taken: false, notice: { reason: "unreachable" } } as never;
		turn.mockResolvedValueOnce(refused);
		expect(await source.turn(false)).toEqual(refused);
		stop();
	});

	it("asks again where it is looked at, once at a time", async () => {
		const { source, read, says, reads, hold } = backend(undefined);
		says({ offered: false, link: false, hosted: 0 });
		const stop = source.start();
		await settled();
		// Offered from the CLI, which tells no window.
		hold(true);
		source.look();
		source.look();
		expect(read).toHaveBeenCalledTimes(2);
		reads[0](OFF);
		await settled();
		expect(source.getSnapshot()).toEqual(OFF);
		stop();
	});

	it("stops asking and listening once nobody needs it", async () => {
		const { source, read, unlisten } = backend(undefined);
		const one = source.start();
		const two = source.start();
		await settled();
		one();
		one();
		await vi.advanceTimersByTimeAsync(3_000);
		expect(read).toHaveBeenCalledTimes(2);
		two();
		expect(unlisten).toHaveBeenCalledTimes(1);
		await vi.advanceTimersByTimeAsync(120_000);
		expect(read).toHaveBeenCalledTimes(2);
	});
});
