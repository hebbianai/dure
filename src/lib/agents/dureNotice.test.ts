import { describe, expect, it } from "vitest";
import vectors from "../../../crates/dure-app/control-plane/testdata/dure-notice-v1.json";
import { dureNoticeRow, splitDureNotice } from "./dureNotice";

describe("splitDureNotice", () => {
	it("reads each notice the control plane writes, as the shared table says", () => {
		expect(vectors.schemaVersion).toBe(1);
		expect(vectors.notices.length).toBeGreaterThan(0);
		for (const notice of vectors.notices) {
			expect(splitDureNotice(notice.input)).toEqual({
				title: notice.shownTitle,
				markdown: notice.shownMarkdown,
			});
		}
	});

	it("leaves every other message as it was written", () => {
		expect(vectors.notNotices.length).toBeGreaterThan(0);
		for (const text of vectors.notNotices) {
			expect(splitDureNotice(text)).toBeNull();
		}
		expect(splitDureNotice("")).toBeNull();
	});

	it("reads a notice that is only its header", () => {
		expect(splitDureNotice("[dure · work-6 was stopped]")).toEqual({
			title: "work-6 was stopped",
			markdown: "",
		});
	});
});

describe("dureNoticeRow", () => {
	const notice =
		"[dure · work-6 finished a turn]\n\nYour child Run **work-6**.";

	it("shows the agent's input that carries the header as Dure's notice", () => {
		expect(dureNoticeRow("user", notice)).toEqual({
			type: "dure_notice",
			title: "work-6 finished a turn",
			markdown: "Your child Run **work-6**.",
		});
	});

	it("leaves the agent's own words and the person's message as messages", () => {
		expect(dureNoticeRow("assistant", notice)).toBeNull();
		expect(dureNoticeRow("user", "Fix #12 with a worker")).toBeNull();
	});
});
