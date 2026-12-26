import { describe, expect, it } from "vitest";
import { dictationFailure, downloadPercent, modelSize, withDictation } from "@/lib/dictation/dictationText";

describe("withDictation", () => {
	it("starts an empty draft with what was said", () => {
		expect(withDictation("", " 안녕하세요 ")).toBe("안녕하세요");
	});

	it("puts a space between the draft and what was said", () => {
		expect(withDictation("fix the test", "그리고 push 해줘")).toBe("fix the test 그리고 push 해줘");
	});

	it("adds nothing after a space or a line break the draft ends with", () => {
		expect(withDictation("first line\n", "second")).toBe("first line\nsecond");
		expect(withDictation("so ", "then")).toBe("so then");
	});

	it("leaves the draft alone when nothing was said", () => {
		expect(withDictation("draft", "  ")).toBe("draft");
	});
});

describe("downloadPercent", () => {
	it("counts up to 99 and waits there for the check", () => {
		expect(downloadPercent({ modelBytes: 200, receivedBytes: 0 })).toBe(0);
		expect(downloadPercent({ modelBytes: 200, receivedBytes: 101 })).toBe(50);
		expect(downloadPercent({ modelBytes: 200, receivedBytes: 200 })).toBe(99);
		// The file can be a little longer than its publisher's round figure.
		expect(downloadPercent({ modelBytes: 200, receivedBytes: 230 })).toBe(99);
	});

	it("is 0 while the length is unknown", () => {
		expect(downloadPercent({ modelBytes: 0, receivedBytes: 10 })).toBe(0);
	});
});

describe("modelSize", () => {
	it("reads in megabytes", () => {
		expect(modelSize(547 * 1024 * 1024)).toBe("547 MB");
	});
});

describe("dictationFailure", () => {
	it("names the microphone, the download and the file apart", () => {
		const microphone = dictationFailure("microphone_unavailable");
		expect(dictationFailure("recording_failed")).toBe(microphone);
		const download = dictationFailure("model_download_failed");
		const corrupt = dictationFailure("model_corrupt");
		const reading = dictationFailure("engine_failed");
		expect(new Set([microphone, download, corrupt, reading]).size).toBe(4);
	});

	it("has words for a failure with no code", () => {
		expect(dictationFailure(new Error("boom"))).toBe(dictationFailure("engine_failed"));
	});
});
