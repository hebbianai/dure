import { beforeEach, describe, expect, it, vi } from "vitest";
import { base64ToBytes } from "@/lib/platform/base64";
import type { PersonalCommand, PersonalOutcome } from "./personalCommands";
import { sendFile } from "./talkUploads";

const MIB = 1024 * 1024;
const SMALL = 128 * 1024;
const bytesOf = (length: number) => Uint8Array.from({ length }, (_, at) => (at * 31) % 251);
const outgoing = (bytes: Uint8Array<ArrayBuffer>) => ({ name: "plan.pdf", mediaType: "application/pdf", bytes, clientId: "c-1-f0" });

describe("a file the person sends", () => {
	const command = vi.fn<(command: PersonalCommand) => Promise<PersonalOutcome>>();
	/** The steps asked for: which, and from where or under which name. */
	let steps: (readonly [string, (number | string)?])[] = [];
	/** What each upload brought, in the order they began. */
	let uploads: Uint8Array[] = [];
	/** What becomes of the step asked for now, where it isn't simply done:
	 * its answer is lost, or the computer forgot the upload before it. */
	let mishap: (asked: PersonalCommand) => "lost" | "forgotten" | undefined = () => undefined;

	/** As the backend does: bytes that are there are not written twice. */
	const done = (asked: PersonalCommand): PersonalOutcome => {
		if (asked.do === "upload_begin") {
			uploads.push(new Uint8Array());
			return { result: { upload: String(uploads.length - 1) } };
		}
		if (asked.do === "upload_end") return { result: { reply: { reply: "uploaded", attachment: "att-7" } } };
		if (asked.do !== "upload_part") throw new Error(`no step: ${asked.do}`);
		const there = uploads[Number(asked.upload)]!;
		const part = base64ToBytes(asked.data);
		if (asked.offset + part.length <= there.length) return { result: { received: there.length } };
		expect(asked.offset).toBe(there.length);
		uploads[Number(asked.upload)] = Uint8Array.from([...there, ...part]);
		return { result: { received: asked.offset + part.length } };
	};

	beforeEach(() => {
		steps = [];
		uploads = [];
		mishap = () => undefined;
		command.mockReset().mockImplementation(async (asked) => {
			steps.push([asked.do, "offset" in asked ? asked.offset : "clientId" in asked ? asked.clientId : undefined]);
			const what = mishap(asked);
			if (what === "forgotten") return { failed: "upload_unknown" };
			const answer = done(asked);
			if (what === "lost") throw new Error("the link broke");
			return answer;
		});
	});

	it("goes in few long parts", async () => {
		const bytes = bytesOf(2 * MIB + 5);
		const progress: number[] = [];
		const sent = await sendFile(command, "cnv-1", outgoing(bytes), { onProgress: (there) => progress.push(there) });
		expect(sent).toMatchObject({ id: "att-7", name: "plan.pdf", bytes: bytes.length });
		expect(uploads).toEqual([bytes]);
		expect(steps).toEqual([
			["upload_begin", "c-1-f0"],
			["upload_part", 0],
			["upload_part", MIB],
			["upload_part", 2 * MIB],
			["upload_end", undefined],
		]);
		expect(progress).toEqual([MIB, 2 * MIB, bytes.length]);
	});

	it("goes on after an answer was lost, with the same part once more", async () => {
		const bytes = bytesOf(2 * MIB);
		let broke = false;
		mishap = (asked) => {
			if (broke || asked.do !== "upload_part" || asked.offset === 0) return undefined;
			broke = true;
			return "lost";
		};
		expect(await sendFile(command, "cnv-1", outgoing(bytes))).toMatchObject({ id: "att-7" });
		expect(uploads).toEqual([bytes]);
		expect(steps.map(([, at]) => at)).toEqual(["c-1-f0", 0, MIB, MIB, undefined]);
	});

	it("begins again once in short parts where the computer waited too long, and its progress never goes back", async () => {
		const bytes = bytesOf(MIB + SMALL);
		mishap = (asked) => (uploads.length === 1 && asked.do === "upload_part" && asked.offset > 0 ? "forgotten" : undefined);
		const progress: number[] = [];
		const sent = await sendFile(command, "cnv-1", outgoing(bytes), { onProgress: (there) => progress.push(there) });
		expect(sent).toMatchObject({ id: "att-7" });
		expect(uploads[1]).toEqual(bytes);
		// Under the same name, so that it is one file whatever came of the first.
		expect(steps.filter(([step]) => step === "upload_begin")).toEqual([
			["upload_begin", "c-1-f0"],
			["upload_begin", "c-1-f0"],
		]);
		expect(steps.slice(4, 6)).toEqual([
			["upload_part", 0],
			["upload_part", SMALL],
		]);
		expect(progress).toEqual([MIB, MIB + SMALL]);
	});

	it("says why once that fails too", async () => {
		const bytes = bytesOf(MIB);
		mishap = (asked) => (asked.do === "upload_part" ? "forgotten" : undefined);
		expect(await sendFile(command, "cnv-1", outgoing(bytes))).toEqual({ refused: { reason: "computer.upload_unknown" } });
		expect(uploads.length).toBe(2);

		command.mockReset().mockRejectedValue(new Error("no link"));
		expect(await sendFile(command, "cnv-1", outgoing(bytes))).toEqual({ refused: { reason: "computer.unavailable" } });
		expect(command).toHaveBeenCalledTimes(2);
	});

	it("is sent no further once the person took it out", async () => {
		const stop = new AbortController();
		const sending = sendFile(command, "cnv-1", outgoing(bytesOf(3 * MIB)), {
			signal: stop.signal,
			onProgress: () => stop.abort(),
		});
		await expect(sending).rejects.toThrow();
		expect(steps.map(([step]) => step)).toEqual(["upload_begin", "upload_part"]);
	});
});
