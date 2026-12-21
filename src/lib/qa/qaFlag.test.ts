import { afterEach, describe, expect, it, vi } from "vitest";
import {
	parseQaFlag,
	readQaFlag,
	resetQaFlagCacheForTest,
} from "@/lib/qa/qaFlag";

describe("QA flag parser and reader", () => {
	afterEach(() => {
		resetQaFlagCacheForTest();
		vi.unstubAllGlobals();
	});

	it("parses exact whitespace-separated tokens without matching substrings", () => {
		const parsed = parseQaFlag("diffpane deskswitch");
		expect(parsed.tokens.has("diffpane")).toBe(true);
		expect(parsed.tokens.has("deskswitch")).toBe(true);
		expect(parsed.tokens.has("diff")).toBe(false);
		expect(parsed.tokens.has("perf")).toBe(false);
		expect(parsed.json).toBeUndefined();
	});

	it("parses key=value pairs and key:value directives while keeping path values intact", () => {
		const parsed = parseQaFlag(
			[
				"localproject=/tmp/full/diffpane perf dir",
				"hmuxconversion-project=/tmp/deskswitch-repo",
				"hmuxcredential-profile=selected",
				'agentremoval={"runId":"r1","home":"/tmp/designmode/full"}',
				"designmode:http://localhost:1443/layout/paste",
				"pane-focus-history:1234-5678",
			].join("\n"),
		);

		expect(parsed.pairs.get("localproject")).toBe(
			"/tmp/full/diffpane perf dir",
		);
		expect(parsed.pairs.get("hmuxconversion-project")).toBe(
			"/tmp/deskswitch-repo",
		);
		expect(parsed.pairs.get("hmuxcredential-profile")).toBe("selected");
		expect(parsed.pairs.get("agentremoval")).toBe(
			'{"runId":"r1","home":"/tmp/designmode/full"}',
		);
		expect(parsed.directives.get("designmode")).toBe(
			"http://localhost:1443/layout/paste",
		);
		expect(parsed.directives.get("pane-focus-history")).toBe("1234-5678");
		// None of the substrings inside paths, URLs, or JSON values become tokens.
		expect(parsed.tokens.size).toBe(0);
	});

	it("parses JSON fixtures without exposing any path substrings as tokens or pairs", () => {
		const parsed = parseQaFlag(
			JSON.stringify({
				runId: "abc",
				home: "/tmp/dure-ssh-registration.123/diffpane/deskswitch/designmode/full",
				host: "127.0.0.1",
				port: 2222,
			}),
		);
		expect(parsed.json).toEqual({
			runId: "abc",
			home: "/tmp/dure-ssh-registration.123/diffpane/deskswitch/designmode/full",
			host: "127.0.0.1",
			port: 2222,
		});
		expect(parsed.tokens.size).toBe(0);
		expect(parsed.pairs.size).toBe(0);
		expect(parsed.directives.size).toBe(0);
	});

	it("fetches /__qa_flag once for cached readers and re-fetches when fresh is requested", async () => {
		const fetchMock = vi
			.fn()
			.mockResolvedValueOnce({ ok: true, text: async () => "diffpane\n" })
			.mockResolvedValueOnce({
				ok: true,
				text: async () => "pane-focus-history:run-2",
			});
		vi.stubGlobal("fetch", fetchMock);

		const first = await readQaFlag();
		const second = await readQaFlag();
		expect(first.tokens.has("diffpane")).toBe(true);
		expect(second).toBe(first);
		expect(fetchMock).toHaveBeenCalledTimes(1);

		const fresh = await readQaFlag({ fresh: true });
		expect(fresh.directives.get("pane-focus-history")).toBe("run-2");
		expect(fetchMock).toHaveBeenCalledTimes(2);
	});
});
