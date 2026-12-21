import { describe, expect, it } from "vitest";
import type { TeamMessage, TeamPrincipal } from "@/lib/team/teamModel";
import {
	canPreviewTextAttachment,
	decodeBase64Utf8,
	extractWorkSideFiles,
} from "@/lib/work/workSideFiles";

const directory = new Map<string, TeamPrincipal>([
	["prn-me", { id: "prn-me", kind: "person", name: "You", handle: "you" }],
	[
		"prn-agent",
		{
			id: "prn-agent",
			kind: "agent",
			owner: "prn-me",
			name: "login-fix",
			handle: "login-fix",
			agentId: "agent-a",
		},
	],
]);

function msg(
	over: Partial<TeamMessage> & { seq: number; author: string; body: string },
): TeamMessage {
	return {
		id: `m-${over.seq}`,
		conversation: "dm-1",
		createdAtMs: 1_000_000 + over.seq * 1_000,
		mentions: [],
		clientId: `cid-${over.seq}`,
		replies: 0,
		shownAs: "agent",
		reactions: [],
		...over,
	};
}

describe("extractWorkSideFiles", () => {
	it("collects agent attachments and GitHub PR/issue links newest first, ignoring person messages and deleted messages", () => {
		const messages: TeamMessage[] = [
			msg({
				seq: 1,
				author: "prn-agent",
				body: "Started on https://github.com/hebbianai/dure/issues/412.",
				attachments: [
					{
						id: "f-old",
						name: "trace.log",
						mediaType: "text/plain",
						bytes: 1200,
						sha256: "1".repeat(64),
					},
				],
			}),
			msg({
				seq: 2,
				author: "prn-me",
				body: "See https://github.com/hebbianai/dure/issues/999",
				attachments: [
					{
						id: "f-person",
						name: "screenshot.png",
						mediaType: "image/png",
						bytes: 5000,
						sha256: "2".repeat(64),
					},
				],
			}),
			msg({
				seq: 3,
				author: "prn-agent",
				deletedAtMs: 1_005_000,
				body: "https://github.com/hebbianai/dure/pull/777",
				attachments: [
					{
						id: "f-del",
						name: "deleted.md",
						mediaType: "text/markdown",
						bytes: 100,
						sha256: "3".repeat(64),
					},
				],
			}),
			msg({
				seq: 4,
				author: "prn-agent",
				body: "Opened https://github.com/hebbianai/dure/pull/418 for https://github.com/hebbianai/dure/issues/412#issuecomment-12.",
				attachments: [
					{
						id: "f-new",
						name: "release-notes.md",
						mediaType: "text/markdown",
						bytes: 3400,
						sha256: "4".repeat(64),
					},
				],
			}),
		];

		const model = extractWorkSideFiles(messages, directory, "prn-me");
		expect(model.files.map((item) => [item.seq, item.attachment.name])).toEqual([
			[4, "release-notes.md"],
			[1, "trace.log"],
		]);
		expect(
			model.links.map((link) => [link.seq, link.kind, link.number, link.url]),
		).toEqual([
			[4, "pr", 418, "https://github.com/hebbianai/dure/pull/418"],
			[
				4,
				"issue",
				412,
				"https://github.com/hebbianai/dure/issues/412#issuecomment-12",
			],
		]);
	});
});

describe("canPreviewTextAttachment & decodeBase64Utf8", () => {
	it("allows small text and code files and rejects large or binary files", () => {
		expect(
			canPreviewTextAttachment({
				name: "notes.md",
				mediaType: "application/octet-stream",
				bytes: 2048,
			}),
		).toBe(true);
		expect(
			canPreviewTextAttachment({
				name: "report.pdf",
				mediaType: "application/pdf",
				bytes: 2048,
			}),
		).toBe(false);
		expect(
			canPreviewTextAttachment({
				name: "huge.log",
				mediaType: "text/plain",
				bytes: 1024 * 1024,
			}),
		).toBe(false);
	});

	it("decodes UTF-8 base64 payloads", () => {
		const encoded = btoa("hello\nworld");
		expect(decodeBase64Utf8(encoded)).toBe("hello\nworld");
	});
});
