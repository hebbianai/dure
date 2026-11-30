import { describe, expect, it } from "vitest";
import { parseWindowReportRequest } from "./windowReportCollection";

describe("window report request parsing", () => {
	it("normalizes supported requests", () => {
		expect(
			parseWindowReportRequest({
				requestId: "request-1",
				replyWindowLabel: "main",
				projection: "terminal-input",
			}),
		).toEqual({
			requestId: "request-1",
			replyWindowLabel: "main",
			projection: "terminal-input",
		});
	});

	it("accepts ids and labels up to 256 code units", () => {
		const longest = "r".repeat(256);
		expect(
			parseWindowReportRequest({
				requestId: longest,
				replyWindowLabel: longest,
			}),
		).toEqual({ requestId: longest, replyWindowLabel: longest });
	});

	it.each([
		null,
		{},
		{ requestId: "", replyWindowLabel: "main" },
		{ requestId: "request-1", replyWindowLabel: "" },
		{ requestId: "r".repeat(257), replyWindowLabel: "main" },
		{ requestId: "request-1", replyWindowLabel: "w".repeat(257) },
		{ requestId: 1, replyWindowLabel: "main" },
		{
			requestId: "request-1",
			replyWindowLabel: "main",
			projection: "unsupported",
		},
	])("rejects malformed request boundaries", (value) => {
		expect(parseWindowReportRequest(value)).toBeUndefined();
	});
});
