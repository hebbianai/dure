import { beforeEach, describe, expect, it, vi } from "vitest";
import { base64ToBytes } from "@/lib/platform/base64";
import type { PersonalCommand, PersonalOutcome } from "./personalCommands";
import type { ComposerItem } from "./composerPictures";
import { createTalkUploads } from "./talkUploads";

const MIB = 1024 * 1024;
const SMALL = 128 * 1024;
const bytesOf = (length: number) => Uint8Array.from({ length }, (_, at) => (at * 31) % 251);
const fileOf = (bytes: Uint8Array<ArrayBuffer>, id = "c-1-f0"): ComposerItem => ({
	id,
	name: "plan.pdf",
	file: new Blob([bytes], { type: "application/pdf" }),
});

describe("the files the person sends", () => {
	const command = vi.fn<(command: PersonalCommand) => Promise<PersonalOutcome>>();
	/** The steps asked for: which, and from where or under which name. */
	let steps: (readonly [string, (number | string)?])[] = [];
	/** What each upload brought, in the order they began. */
	let uploads: Uint8Array[] = [];
	/** What becomes of the step asked for now, where it isn't simply done:
	 * its answer is lost, it does not get there in time, or the computer forgot
	 * the upload before it. */
	let mishap: (asked: PersonalCommand) => "lost" | "late" | "forgotten" | undefined = () => undefined;

	/** As the backend does: bytes that are there are not written twice. */
	const done = (asked: PersonalCommand): PersonalOutcome => {
		if (asked.do === "upload_begin") {
			uploads.push(new Uint8Array());
			return { result: { upload: String(uploads.length - 1) } };
		}
		if (asked.do === "upload_end") return { result: { reply: { reply: "uploaded", attachment: "att-7" } } };
		if (asked.do === "upload_cancel") return { result: { cancelled: true } };
		if (asked.do !== "upload_part") throw new Error(`no step: ${asked.do}`);
		const there = uploads[Number(asked.upload)]!;
		const part = base64ToBytes(asked.data);
		if (asked.offset + part.length <= there.length) return { result: { received: there.length } };
		expect(asked.offset).toBe(there.length);
		uploads[Number(asked.upload)] = Uint8Array.from([...there, ...part]);
		return { result: { received: asked.offset + part.length } };
	};

	let shares: number[] = [];
	const send = (items: readonly ComposerItem[], stop = new AbortController(), to = createTalkUploads(command, "cnv-1")) =>
		to.send(items, { signal: stop.signal, onProgress: (share) => shares.push(share) });

	beforeEach(() => {
		shares = [];
		steps = [];
		uploads = [];
		mishap = () => undefined;
		command.mockReset().mockImplementation(async (asked) => {
			steps.push([asked.do, "offset" in asked ? asked.offset : "clientId" in asked ? asked.clientId : undefined]);
			const what = mishap(asked);
			if (what === "forgotten") return { failed: "upload_unknown" };
			if (what === "late") return { failed: "unavailable" };
			const answer = done(asked);
			if (what === "lost") throw new Error("the link broke");
			return answer;
		});
	});

	it("goes in few long parts", async () => {
		const bytes = bytesOf(2 * MIB + 5);
		const sent = await send([fileOf(bytes)]);
		expect(sent).toEqual({ attachments: ["att-7"] });
		expect(uploads).toEqual([bytes]);
		expect(steps).toEqual([
			["upload_begin", "c-1-f0"],
			["upload_part", 0],
			["upload_part", MIB],
			["upload_part", 2 * MIB],
			["upload_end", undefined],
		]);
		const whole = bytes.length;
		expect(shares).toEqual([MIB / whole, (2 * MIB) / whole, 1, 1]);
	});

	it("goes on after an answer was lost, with the same part once more", async () => {
		const bytes = bytesOf(2 * MIB);
		let broke = false;
		mishap = (asked) => {
			if (broke || asked.do !== "upload_part" || asked.offset === 0) return undefined;
			broke = true;
			return "lost";
		};
		expect(await send([fileOf(bytes)])).toEqual({ attachments: ["att-7"] });
		expect(uploads).toEqual([bytes]);
		expect(steps.map(([, at]) => at)).toEqual(["c-1-f0", 0, MIB, MIB, undefined]);
	});

	it("begins again once in short parts where the computer waited too long, and its progress never goes back", async () => {
		const bytes = bytesOf(MIB + SMALL);
		mishap = (asked) => (uploads.length === 1 && asked.do === "upload_part" && asked.offset > 0 ? "forgotten" : undefined);
		const sent = await send([fileOf(bytes)]);
		expect(sent).toEqual({ attachments: ["att-7"] });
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
		expect(shares).toEqual([MIB / bytes.length, 1, 1]);
	});

	it("goes in short parts over a link too slow for long ones, and so do the files after it", async () => {
		mishap = (asked) => (asked.do === "upload_part" && asked.data.length > SMALL * 2 ? "late" : undefined);
		const files = [bytesOf(3 * SMALL), bytesOf(2 * SMALL)];
		const sent = await send(files.map((bytes, at) => fileOf(bytes, `c-${at}`)));
		expect(sent).toEqual({ attachments: ["att-7", "att-7"] });
		expect(uploads).toEqual([new Uint8Array(), ...files]);
		expect(steps.filter(([step]) => step === "upload_part").map(([, at]) => at)).toEqual([0, 0, 0, SMALL, 2 * SMALL, 0, SMALL]);
	});

	it("goes again in long parts where only the word that it is kept was lost", async () => {
		const ends: string[] = [];
		mishap = (asked) => {
			if (asked.do !== "upload_end") return undefined;
			ends.push(asked.upload);
			return ends.length === 1 ? "lost" : ends.length === 2 ? "forgotten" : undefined;
		};
		expect(await send([fileOf(bytesOf(MIB + 5))])).toEqual({ attachments: ["att-7"] });
		expect(ends).toEqual(["0", "0", "1"]);
		expect(steps.filter(([step]) => step === "upload_part").map(([, at]) => at)).toEqual([0, MIB, 0, MIB]);
	});

	it("says why once that fails too", async () => {
		const file = fileOf(bytesOf(MIB));
		mishap = (asked) => (asked.do === "upload_part" ? "forgotten" : undefined);
		expect(await send([file])).toEqual({ problem: "talk.refused.unsent" });
		expect(uploads.length).toBe(2);

		command.mockReset().mockRejectedValue(new Error("no link"));
		expect(await send([file])).toEqual({ problem: "talk.refused.unreachable" });
		expect(command).toHaveBeenCalledTimes(2);

		// A computer from before files could be sent knows none of the steps.
		command.mockReset().mockResolvedValue({ failed: "invalid_request" });
		expect(await send([file])).toEqual({ problem: "talk.refused.update" });
		expect(command).toHaveBeenCalledTimes(1);

		const gone = Object.assign(new Blob(["x"]), { arrayBuffer: () => Promise.reject(new Error("gone")) });
		expect(await send([{ id: "c-2", name: "gone.txt", file: gone }])).toEqual({ problem: "talk.refused.unreadable" });
	});

	it("goes one after another, and sends none twice when the answer is sent again", async () => {
		const to = createTalkUploads(command, "cnv-1");
		const picture = { id: "c-2", mediaType: "image/png", dataB64: btoa("picture!!") } as const;
		const items = [fileOf(bytesOf(9), "c-1"), { id: "c-2", name: "shot.png", picture }, fileOf(bytesOf(18), "c-3")];
		mishap = (asked) => ("clientId" in asked && asked.clientId === "c-3" ? "lost" : undefined);
		expect(await send(items, undefined, to)).toEqual({ problem: "talk.refused.unreachable" });
		expect(shares).toEqual([0.25, 0.25, 0.5, 0.5]);
		expect(String.fromCharCode(...uploads[1]!)).toBe("picture!!");

		mishap = () => undefined;
		steps = [];
		expect(await send(items, undefined, to)).toEqual({ attachments: ["att-7", "att-7", "att-7"] });
		expect(steps.map(([, at]) => at)).toEqual(["c-3", 0, undefined]);

		// The computer kept them no longer.
		to.forget();
		steps = [];
		await send(items, undefined, to);
		expect(steps.filter(([step]) => step === "upload_begin")).toHaveLength(3);
	});

	it("stops at once when the person takes it back, and the computer lets go of it", async () => {
		const stop = new AbortController();
		command.mockImplementation((asked) => {
			steps.push([asked.do, "upload" in asked ? asked.upload : undefined]);
			// The part never arrives, as on a link that hangs.
			return asked.do === "upload_part" ? new Promise(() => {}) : Promise.resolve(done(asked));
		});
		const sending = send([fileOf(bytesOf(3 * MIB))], stop);
		await vi.waitFor(() => expect(steps).toHaveLength(2));
		stop.abort();
		await expect(sending).rejects.toThrow();
		expect(steps).toEqual([
			["upload_begin", undefined],
			["upload_part", "0"],
			["upload_cancel", "0"],
		]);
	});
});
