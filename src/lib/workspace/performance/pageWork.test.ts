import { describe, expect, it } from "vitest";
import { notePageRead, PageWork, pageWork, parsePageWork } from "./pageWork";

describe("window page work", () => {
	it("takes rates from bounded checkpoints without resetting the totals on a read", () => {
		const work = new PageWork();
		work.checkpoint(0);
		expect(work.snapshot(0).perMinute).toBeNull();
		work.counts["event.chat"] = 20;
		work.checkpoint(10_000);
		const early = work.snapshot(10_000);
		expect(early.perMinute?.["event.chat"]).toBe(120);
		for (let time = 10_250; time <= 70_000; time += 250) {
			work.counts["event.chat"]++;
			work.checkpoint(time);
		}
		work.current.terminals = 5;
		const sample = work.snapshot(70_000);
		expect(sample).toMatchObject({
			intervalMs: 60_000,
			totals: { "event.chat": 260 },
			perMinute: { "event.chat": 240 },
			current: { terminals: 5 },
		});
		expect(early.totals["event.chat"]).toBe(20);
		expect(early.current.terminals).toBe(0);
		expect(work.snapshot(70_000)).toEqual(sample);
		expect(work.snapshot(140_000).perMinute).toBeNull();
	});

	it("retains only known operation names and numbers across window replies", () => {
		const previous = pageWork.counts["read.agent_conversation.read"];
		notePageRead("agent_conversation.read");
		notePageRead("private-operation");
		const sample = pageWork.snapshot(10);
		expect(sample.totals["read.agent_conversation.read"]).toBe(previous + 1);
		expect(JSON.stringify(sample)).not.toContain("private");
		const extra = {
			...sample,
			current: { ...sample.current, title: "private" },
			totals: { ...sample.totals, path: "private" },
		};
		expect(parsePageWork(extra)).toEqual(sample);
		expect(parsePageWork(undefined)).toBeUndefined();
		expect(parsePageWork({ ...extra, intervalMs: 61_000 })).toBeUndefined();
		for (const invalid of [-1, "private", 0.5, Infinity, NaN]) {
			expect(
				parsePageWork({
					...extra,
					current: { ...extra.current, chats: invalid },
				}),
			).toBeUndefined();
		}
	});
});
