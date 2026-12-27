import { createHash } from "node:crypto";
import { describe, expect, it, vi } from "vitest";
import { base64ToBytes, bytesToBase64 } from "@/lib/platform/base64";
import type { TeamAttachment } from "@/lib/team/teamModel";
import { createWorkspaceFiles, type FileCalls, MAX_FILE_BYTES } from "@/lib/team/client/workspaceFiles";
import { noticeKey } from "@/lib/team/teamNotices";

const CNV = "cnv-1";
const PART = 128 * 1024;
const UNREACHED = { code: "team_unreachable" };
const sha256 = (bytes: Uint8Array) => createHash("sha256").update(bytes).digest("hex");
/** Bytes that differ from part to part. */
const bytesOf = (length: number) => Uint8Array.from({ length }, (_, at) => (at * 31 + (at >> 9)) % 251);
const outgoing = (bytes: Uint8Array<ArrayBuffer>) => ({ name: "plan.md", mediaType: "text/markdown", bytes, clientId: "file-1" });
const attached = (bytes: Uint8Array, more: Partial<TeamAttachment> = {}): TeamAttachment => ({
	id: "att-1",
	name: "plan.md",
	mediaType: "text/markdown",
	bytes: bytes.length,
	sha256: sha256(bytes),
	...more,
});

/** A backend that keeps one file, and what it was asked. */
function backend(kept = new Uint8Array()) {
	const steps: Record<string, unknown>[] = [];
	let coming = new Uint8Array();
	const calls = {
		upload: vi.fn(async (step: Record<string, unknown>): Promise<unknown> => {
			steps.push(step);
			if (step.do === "begin") return { upload: "0f1e" };
			if (step.do === "end") return { reply: { reply: "uploaded", attachment: "att-1" } };
			coming = Uint8Array.from([...coming, ...base64ToBytes(step.data as string)]);
			return { received: coming.length };
		}),
		file: vi.fn(async (asked: Record<string, unknown>): Promise<unknown> => {
			const { offset, limit } = asked as { offset: number; limit: number };
			const data = kept.subarray(offset, offset + limit);
			return { file: attached(kept), data: bytesToBase64(data), more: offset + data.length < kept.length };
		}),
	} satisfies FileCalls;
	return { calls, steps, received: () => coming, files: createWorkspaceFiles(calls) };
}

describe("a file of the person's", () => {
	it("goes in parts, after what it is and before it is kept", async () => {
		const there = backend();
		const bytes = bytesOf(2 * PART + 5);
		const sent: number[] = [];
		const file = await there.files.send(CNV, outgoing(bytes), { onProgress: (done) => sent.push(done) });
		expect(file).toEqual(attached(bytes));
		expect(there.received()).toEqual(bytes);
		expect(there.steps[0]).toEqual({
			do: "begin",
			conversation: CNV,
			name: "plan.md",
			clientId: "file-1",
			bytes: bytes.length,
			sha256: sha256(bytes),
		});
		expect(there.steps.slice(1).map(({ do: step, upload, offset }) => [step, upload, offset])).toEqual([
			["part", "0f1e", 0],
			["part", "0f1e", PART],
			["part", "0f1e", 2 * PART],
			["end", "0f1e", undefined],
		]);
		expect(sent).toEqual([PART, 2 * PART, bytes.length]);
	});

	it("is not sent when it is empty, or larger than a file may be", async () => {
		const there = backend();
		expect(await there.files.send(CNV, outgoing(new Uint8Array()))).toEqual({
			refused: { reason: "invalid_file.no_bytes" },
		});
		expect(await there.files.send(CNV, outgoing(new Uint8Array(MAX_FILE_BYTES + 1)))).toEqual({
			refused: { reason: "invalid_file.too_large" },
		});
		expect(there.calls.upload).not.toHaveBeenCalled();
	});

	it("is not sent on after a step that failed, and says why", async () => {
		const bytes = bytesOf(2 * PART);
		const steps = [
			{ at: 1, answer: { refused: { refused: "denied" } }, reason: "denied" },
			{ at: 1, answer: { upload: 7 }, reason: "unreadable" },
			{
				at: 1,
				answer: { code: "team_refused", refusal: { refused: "invalid_file", why: "path" } },
				fails: true,
				reason: "invalid_file.path",
			},
			{ at: 2, answer: UNREACHED, fails: true, reason: "unavailable" },
			{ at: 2, answer: { received: 1 }, reason: "unreadable" },
			{ at: 3, answer: { code: "team_hosting_failed", because: "upload_lost" }, fails: true, reason: "hosting.upload_lost" },
			{ at: 4, answer: { reply: { reply: "posted", seq: 1 } }, reason: "unreadable" },
		];
		for (const { at, answer, fails, reason } of steps) {
			const there = backend();
			const answers = there.calls.upload.getMockImplementation();
			there.calls.upload.mockImplementation(async (step) => {
				if (there.calls.upload.mock.calls.length < at) return answers?.(step);
				if (fails) throw answer;
				return answer;
			});
			expect(await there.files.send(CNV, outgoing(bytes))).toEqual({ refused: expect.objectContaining({ reason }) });
			expect(there.calls.upload).toHaveBeenCalledTimes(at);
		}
	});

	it("stops between two parts once nobody wants it any more", async () => {
		const there = backend();
		const stop = new AbortController();
		const sending = there.files.send(CNV, outgoing(bytesOf(3 * PART)), {
			signal: stop.signal,
			onProgress: () => stop.abort(),
		});
		await expect(sending).rejects.toThrow();
		expect(there.steps.map(({ do: step }) => step)).toEqual(["begin", "part"]);
	});

	it("has words for what can go wrong on its way", () => {
		expect(noticeKey("hosting.upload_busy")).toBe("team.notice.uploadBusy");
		expect(noticeKey("hosting.upload_lost")).toBe("team.notice.uploadLost");
		expect(noticeKey("invalid_file.too_large")).toBe("team.notice.fileTooLarge");
		expect(noticeKey("invalid_file.no_bytes")).toBe("team.notice.fileEmpty");
		for (const reason of ["member.storage", "disk_low"]) expect(noticeKey(reason)).toBe("team.notice.noRoom");
		expect(noticeKey("too_many_attachments")).toBe("team.notice.tooManyFiles");
		expect(noticeKey("unknown_attachment")).toBe("team.notice.fileGone");
		for (const why of ["path", "hidden_character", "control_character", "not_one_line", "too_long"])
			expect(noticeKey(`invalid_file.${why}`)).toBe("team.notice.fileName");
	});
});

describe("a file a message carries", () => {
	const at = { conversation: CNV, seq: 4 };

	it("is read in parts, through that message", async () => {
		const bytes = bytesOf(PART + 5);
		const there = backend(bytes);
		expect(await there.files.read(at, attached(bytes))).toEqual(bytes);
		expect(there.calls.file.mock.calls).toEqual([
			[{ conversation: CNV, seq: 4, attachment: "att-1", offset: 0, limit: PART }],
			[{ conversation: CNV, seq: 4, attachment: "att-1", offset: PART, limit: PART }],
		]);
	});

	it("is given only when it is the one the message says, whole", async () => {
		const bytes = bytesOf(PART + 5);
		const other = { file: attached(bytes, { id: "att-2" }), data: "AAAA", more: false };
		const cases: [TeamAttachment, unknown?][] = [
			[attached(bytes, { sha256: sha256(bytesOf(3)) })],
			[attached(bytes, { bytes: bytes.length - 1 })],
			[attached(bytes, { bytes: bytes.length + 1 })],
			[attached(bytes, { bytes: MAX_FILE_BYTES + 1 })],
			[attached(bytes), other],
			[attached(bytes), { file: attached(bytes), data: "not base64!", more: false }],
			// Only the last part is short: one byte at a time would never end.
			[attached(bytes), { file: attached(bytes), data: "", more: true }],
			[attached(bytes), { file: attached(bytes), data: "AAAA", more: true }],
		];
		for (const [file, answer] of cases) {
			const there = backend(bytes);
			if (answer) there.calls.file.mockResolvedValue(answer);
			expect(await there.files.read(at, file)).toEqual({ refused: { reason: "unreadable" } });
			expect(there.calls.file.mock.calls.length).toBeLessThanOrEqual(answer ? 1 : 2);
		}
	});

	it("gives its first bytes in one read, for its preview, and whether they are all of it", async () => {
		const bytes = bytesOf(PART + 5);
		const there = backend(bytes);
		expect(await there.files.head(at, attached(bytes), 64)).toEqual({ bytes: bytes.slice(0, 64), whole: false });
		expect(there.calls.file.mock.calls).toEqual([[{ conversation: CNV, seq: 4, attachment: "att-1", offset: 0, limit: 64 }]]);
		const short = bytesOf(10);
		expect(await backend(short).files.head(at, attached(short), 64)).toEqual({ bytes: short, whole: true });
	});

	it("gives no head of another file than the message says", async () => {
		const bytes = bytesOf(10);
		const there = backend(bytes);
		there.calls.file.mockResolvedValue({ file: attached(bytes, { id: "att-2" }), data: "AAAA", more: false });
		expect(await there.files.head(at, attached(bytes), 64)).toEqual({ refused: { reason: "unreadable" } });
	});

	it("says why it can't be read", async () => {
		const bytes = bytesOf(5);
		const there = backend(bytes);
		there.calls.file.mockRejectedValue(UNREACHED);
		expect(await there.files.read(at, attached(bytes))).toEqual({ refused: expect.objectContaining({ reason: "unavailable" }) });
		there.calls.file.mockResolvedValue({ refused: { refused: "denied" } });
		expect(await there.files.read(at, attached(bytes))).toEqual({ refused: expect.objectContaining({ reason: "denied" }) });
	});
});
