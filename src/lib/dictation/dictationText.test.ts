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
		expect(downloadPercent({ modelBytes: 200, receivedBytes: 230 })).toBe(99);
	});

	it("is 0 while the length is unknown", () => {
		expect(downloadPercent({ modelBytes: 0, receivedBytes: 10 })).toBe(0);
	});
});

describe("modelSize", () => {
	it("reads in megabytes below 1 GB and gigabytes from 1 GB up", () => {
		expect(modelSize(190_085_487)).toBe("181 MB");
		expect(modelSize(547 * 1024 * 1024)).toBe("547 MB");
		expect(modelSize(1_081_140_203)).toBe("1.0 GB");
	});
});

describe("dictationFailure", () => {
	it("names the microphone, a stopped recording, the permission, the download and the file apart", () => {
		const { text: microphone } = dictationFailure("microphone_unavailable");
		const stopped = dictationFailure("recording_failed");
		expect(stopped.text).not.toBe(microphone);
		expect(stopped.action).toBeUndefined();
		const permission = dictationFailure("microphone_needs_permission", "macos");
		const download = dictationFailure("model_download_failed");
		const downloadBusy = dictationFailure("download_in_progress");
		const corrupt = dictationFailure("model_corrupt");
		const reading = dictationFailure("engine_failed");
		const unsupported = dictationFailure("engine_unsupported");
		const missing = dictationFailure("microphone_missing");
		expect(
			new Set([
				dictationFailure("model_missing").text,
				missing.text,
				unsupported.text,
				microphone,
				stopped.text,
				permission.text,
				download.text,
				downloadBusy.text,
				corrupt.text,
				reading.text,
			]).size,
		).toBe(10);
	});

	it("offers the system's settings for a permission, and for nothing else", () => {
		const { text, action } = dictationFailure("microphone_needs_permission", "macos");
		// The name the system lists, which is not Dure's own.
		expect(text).toContain("Dure\u00a0Dictation");
		expect(action).toBeDefined();
		expect(dictationFailure("microphone_unavailable").action).toBeUndefined();
	});

	it("names no macOS setting where there is none", () => {
		const windows = dictationFailure("microphone_needs_permission", "windows");
		const linux = dictationFailure("microphone_needs_permission", "linux");
		expect(windows.text).not.toMatch(/Dure\sDictation/);
		expect(windows.text).not.toBe(linux.text);
		expect(linux).toEqual(dictationFailure("microphone_unavailable"));
	});

	it("has words for a failure with no code", () => {
		expect(dictationFailure(new Error("boom"))).toEqual(dictationFailure("engine_failed"));
	});
});
