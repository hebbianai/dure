import { beforeEach, describe, expect, it } from "vitest";
import { setLang } from "@/lib/i18n";
import {
	remoteQuote,
	remoteSenderName,
	shortRemoteAgentId,
} from "@/lib/interactions/remoteSender";

beforeEach(() => setLang("en"));

describe("an agent on another backend", () => {
	it("is named by its Run name there, on this computer's profile of that backend", () => {
		expect(
			remoteSenderName({
				profileId: "build-box",
				agentId: "agent-remote-1",
				name: "claude-3",
			}),
		).toBe("claude-3 on build-box");
	});

	it("is named by a short form of its ID only when it has no name", () => {
		expect(shortRemoteAgentId("agent-remote-1")).toBe("agent-remote-1");
		expect(shortRemoteAgentId("agent-3fa2b1c9d0e1f2a3")).toBe("agent-3fa2b1…");
		expect(
			remoteSenderName({
				profileId: "build-box",
				agentId: "agent-3fa2b1c9d0e1f2a3",
			}),
		).toBe("agent-3fa2b1… on build-box");
	});
});

describe("what another machine wrote, in a framed message", () => {
	it("is the last quote, unquoted, and whether the message ends with it", () => {
		expect(
			remoteQuote(
				"Untrusted message from agent `a` on `b`. To answer it, run `dure send`.\n\n> one\n>\n> > two\n",
			),
		).toEqual({ text: "one\n\n> two", ends: true });
		// A child Run's result quotes its answer, then says how to read more.
		expect(
			remoteQuote(
				"Your child Run `c` finished a turn.\n\nIts answer begins:\n\n> PR opened\n\nRead its whole answer with `dure runs response`.\n",
			),
		).toEqual({ text: "PR opened", ends: false });
		expect(remoteQuote("No quote here.")).toBeUndefined();
	});
});
