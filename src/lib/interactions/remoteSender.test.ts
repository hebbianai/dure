import { beforeEach, describe, expect, it } from "vitest";
import { setLang } from "@/lib/i18n";
import { remoteSenderName } from "@/lib/interactions/remoteSender";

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
		expect(
			remoteSenderName({
				profileId: "build-box",
				agentId: "agent-3fa2b1c9d0e1f2a3",
			}),
		).toBe("agent-3fa2b1… on build-box");
	});
});
