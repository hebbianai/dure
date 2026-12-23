import { describe, expect, it } from "vitest";
import {
	boxPictures,
	quickPictureFile,
	quickPictureRefusal,
	readQuickPicture,
	readQuickPictureOf,
	smallPicture,
} from "@/lib/quickMessage/quickMessagePicture";

const picture = { pngB64: "AQID", width: 1200, height: 800, of: { kind: "window", app: "Timetable" } };

describe("the quick message box's picture (#3098)", () => {
	it("reads what a press would take: a window by its app's name, or the screen", () => {
		expect(readQuickPictureOf({ kind: "window", app: "Timetable" })).toEqual({ kind: "window", app: "Timetable" });
		// The system named no app: still a window.
		expect(readQuickPictureOf({ kind: "window", app: "" })).toEqual({ kind: "window", app: "" });
		expect(readQuickPictureOf({ kind: "screen", app: "ignored" })).toEqual({ kind: "screen" });
		for (const none of [null, undefined, "screen", {}, { kind: "window" }, { kind: "window", app: 3 }, { kind: "area" }]) {
			expect(readQuickPictureOf(none)).toBeNull();
		}
	});

	it("reads a picture the native side took, and drops one that is none", () => {
		expect(readQuickPicture(picture)).toEqual(picture);
		const nones = [
			null,
			"AQID",
			{ ...picture, pngB64: "" },
			{ ...picture, pngB64: 3 },
			{ ...picture, width: 0 },
			{ ...picture, height: 1.5 },
			{ ...picture, width: "1200" },
			{ ...picture, of: { kind: "area" } },
			{ pngB64: "AQID", width: 1, height: 1 },
		];
		for (const none of nones) expect(readQuickPicture(none)).toBeNull();
	});

	it("tells a picture the system was not asked for yet, one it has not allowed, and one that failed", () => {
		expect(quickPictureRefusal("screen_recording_not_asked")).toBe("notAsked");
		expect(quickPictureRefusal("screen_recording_permission")).toBe("notAllowed");
		for (const other of ["screencapture_failed", "unsupported_platform", new Error("ipc"), undefined]) {
			expect(quickPictureRefusal(other)).toBe("failed");
		}
	});

	it("makes the picture a PNG file named by when it was taken, in the person's own time, with no space", () => {
		const read = readQuickPicture(picture);
		if (!read) throw new Error("the picture did not read");
		expect(quickPictureFile(read, new Date(2026, 11, 23, 17, 4, 9))).toEqual({
			fileName: "screen-2026-12-23-170409.png",
			mediaType: "image/png",
			bytes: 3,
			dataB64: "AQID",
		});
		expect(quickPictureFile(read, new Date(2027, 0, 2, 0, 0, 0)).fileName).toBe("screen-2027-01-02-000000.png");
	});

	it("draws no small picture of a file that is no image the page draws", async () => {
		await expect(smallPicture("AQID", "text/plain")).resolves.toBeUndefined();
		await expect(smallPicture("AQID", "image/svg+xml")).resolves.toBeUndefined();
		await expect(smallPicture("AQID", "")).resolves.toBeUndefined();
	});

	it("keeps a file's small picture by its id until it is dropped, and tells those who follow it", () => {
		let told = 0;
		const stop = boxPictures.subscribe(() => {
			told += 1;
		});
		const before = boxPictures.version();
		boxPictures.keep("kept:1", "data:image/png;base64,AQID");
		expect(boxPictures.of("kept:1")).toBe("data:image/png;base64,AQID");
		expect(boxPictures.of("kept:2")).toBeUndefined();
		boxPictures.drop("kept:2");
		expect([told, boxPictures.version() - before]).toEqual([1, 1]);
		boxPictures.drop("kept:1");
		expect(boxPictures.of("kept:1")).toBeUndefined();
		expect([told, boxPictures.version() - before]).toEqual([2, 2]);
		stop();
		boxPictures.keep("kept:3", "data:image/png;base64,AQID");
		expect(told).toBe(2);
		boxPictures.drop("kept:3");
	});

	it("keeps the pictures of the last files only, the oldest going first", () => {
		for (let at = 0; at < 24; at += 1) boxPictures.keep(`many:${at}`, `data:image/png;base64,${at}`);
		expect(boxPictures.of("many:0")).toBeDefined();
		// Kept again, the first is the newest.
		boxPictures.keep("many:0", "data:image/png;base64,again");
		boxPictures.keep("many:24", "data:image/png;base64,24");
		expect(boxPictures.of("many:0")).toBe("data:image/png;base64,again");
		expect(boxPictures.of("many:1")).toBeUndefined();
		expect(boxPictures.of("many:24")).toBeDefined();
		for (let at = 0; at <= 24; at += 1) boxPictures.drop(`many:${at}`);
	});
});
