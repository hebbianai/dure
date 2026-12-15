import { describe, expect, it } from "vitest";
import { parseAgentNoticeV1 } from "./agentNoticeContract";

const remote = {
	kind: "remote_message",
	parts: [],
	revision: "remote-message",
	sender: {
		label: "an agent on build-box",
		remote: {
			profileId: "build-box",
			agentId: "agent-remote-1",
			name: "claude-3",
		},
	},
};

describe("Dure's notice of a message from an agent on another backend", () => {
	it("reads who it is from, typed, or a relay's claim by label alone", () => {
		expect(parseAgentNoticeV1(remote)).toEqual({
			kind: "remote_message",
			revision: "remote-message",
			sender: remote.sender,
		});
		expect(
			parseAgentNoticeV1({
				...remote,
				sender: { label: "an agent on build-box, via a linked computer" },
			}),
		).toEqual({
			kind: "remote_message",
			revision: "remote-message",
			sender: { label: "an agent on build-box, via a linked computer" },
		});
	});

	it("takes nothing it can't read", () => {
		for (const notice of [
			{ ...remote, parts: [{ agentId: null, name: "x", outcome: "exited" }] },
			{ ...remote, sender: undefined },
			{ ...remote, sender: { label: "" } },
			{ ...remote, sender: { ...remote.sender, host: "build.example.test" } },
			{
				...remote,
				sender: { ...remote.sender, remote: { profileId: "build-box" } },
			},
			{ ...remote, extra: true },
		]) {
			expect(parseAgentNoticeV1(notice)).toBeUndefined();
		}
	});
});
