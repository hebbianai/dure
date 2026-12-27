import { describe, expect, it } from "vitest";
import { askedMessagePlace, askedMessageRow } from "@/lib/team/askedMessage";
import type { TeamMessage } from "@/lib/team/teamModel";
import type { TimelineRow } from "@/lib/team/timelineRows";

const day: TimelineRow = { kind: "day", key: "day:0", dayStartMs: 0 };
const message = (seq: number): TimelineRow => ({
	kind: "message",
	key: `message:${seq}`,
	message: { seq } as TeamMessage,
	grouped: false,
});
const rows = [day, message(51), message(52), message(54)];

describe("where the message a person asked to see is", () => {
	it("is here when it is among the rows", () => {
		expect(askedMessagePlace(rows, 52, true)).toBe("here");
		expect(askedMessagePlace(rows, 51, false)).toBe("here");
	});

	it("is here when it is folded under its newer version, in that one's row", () => {
		const newer = { ...message(60), versions: { messages: [{ seq: 53 } as TeamMessage], partial: false } } as TimelineRow;
		expect(askedMessagePlace([...rows, newer], 53, true)).toBe("here");
		expect(askedMessageRow([...rows, newer], 53)).toBe("message:60");
		expect(askedMessageRow([...rows, newer], 54)).toBe("message:54");
		expect(askedMessageRow(rows, 53)).toBeUndefined();
	});

	it("is earlier when it comes before the first one held and the host has more", () => {
		expect(askedMessagePlace(rows, 7, true)).toBe("earlier");
	});

	it("is gone when everything before is held, or when it would be among those held", () => {
		expect(askedMessagePlace(rows, 7, false)).toBe("gone");
		expect(askedMessagePlace(rows, 53, true)).toBe("gone");
		expect(askedMessagePlace(rows, 99, true)).toBe("gone");
	});

	it("says nothing of it before any message is held", () => {
		expect(askedMessagePlace([day], 7, true)).toBe("unread");
		expect(askedMessagePlace([], 7, false)).toBe("unread");
	});
});
