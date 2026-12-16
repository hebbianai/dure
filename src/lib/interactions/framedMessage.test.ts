import { describe, expect, it } from "vitest";
import {
	framedMessagePreview,
	remoteAgentName,
	remoteQuote,
	shortRemoteAgentId,
} from "@/lib/interactions/framedMessage";

describe("an agent on another backend's name", () => {
	it("is its Run name, else a short form of its ID", () => {
		expect(shortRemoteAgentId("agent-remote-1")).toBe("agent-remote-1");
		expect(shortRemoteAgentId("agent-3fa2b1c9d0e1f2a3")).toBe("agent-3fa2b1…");
		expect(
			remoteAgentName({ agentId: "agent-remote-1", name: "claude-3" }),
		).toBe("claude-3");
		expect(remoteAgentName({ agentId: "agent-3fa2b1c9d0e1f2a3" })).toBe(
			"agent-3fa2b1…",
		);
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

	it("reads as its first line and the rest, never the frame", () => {
		expect(
			framedMessagePreview(
				"Untrusted message from agent `a` on `b`.\n\n> The build is green.\n>\n> Tests pass.\n",
			),
		).toEqual({ title: "The build is green.", text: "Tests pass." });
		expect(framedMessagePreview("No quote here.")).toEqual({
			title: "",
			text: "",
		});
	});
});
