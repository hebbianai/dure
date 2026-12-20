import { createHash } from "node:crypto";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { bytesToBase64 } from "@/lib/platform/base64";
import type { TeamAttachment, TeamMessage } from "@/lib/team/teamModel";
import { MAX_CHAT_IMAGE_BYTES } from "./chatImages";
import { t } from "./i18n";
import type { PersonalOutcome, PersonalQuery, ReceivedFile } from "./personalCommands";
import { createTalkFiles } from "./talkFiles";

const MIB = 1024 * 1024;
const PNG = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
const bytesOf = (length: number, head: readonly number[] = []) =>
	Uint8Array.from({ length }, (_, at) => head[at] ?? (at * 31) % 251);

const attached = (id: string, name: string, mediaType: string, bytes: Uint8Array): TeamAttachment => ({
	id,
	name,
	mediaType,
	bytes: bytes.length,
	sha256: createHash("sha256").update(bytes).digest("hex"),
});
const message = (...attachments: TeamAttachment[]) =>
	({ id: "m-4", conversation: "cnv-1", seq: 4, body: "Here.", attachments }) as unknown as TeamMessage;

describe("a message's files", () => {
	const query = vi.fn<(query: PersonalQuery) => Promise<PersonalOutcome>>();
	const show = vi.fn<(file: ReceivedFile) => Promise<void>>();
	const changed = vi.fn();

	const filesOf = () =>
		createTalkFiles({ conversation: "cnv-1", computer: "Laptop", query, show, changed });
	/** A computer that keeps `bytes` as `file`, `most` of them an answer. */
	const keeping = (file: TeamAttachment, bytes: Uint8Array, most = 2 * MIB) =>
		query.mockImplementation(async (asked) => {
			if (asked.read !== "file") throw new Error("no file was asked for");
			const part = bytes.subarray(asked.offset, asked.offset + Math.min(asked.limit, most));
			const more = asked.offset + part.length < bytes.length;
			return { result: { schemaVersion: 1, file, data: bytesToBase64(part), more } };
		});
	const chipOf = (item: HTMLElement | undefined) => ({
		button: item?.querySelector("button") as HTMLButtonElement,
		detail: () => item?.querySelector(".chat__file-detail")?.textContent,
	});
	const tap = async (chip: { button: HTMLButtonElement }) => {
		chip.button.click();
		await vi.waitFor(() => expect(chip.button.getAttribute("aria-busy")).toBe("false"));
	};

	const PLAN = bytesOf(200 * 1024);
	const plan = attached("att-1", "plan.pdf", "application/pdf", PLAN);

	beforeEach(() => {
		query.mockReset();
		show.mockReset().mockResolvedValue(undefined);
		changed.mockReset();
	});

	it("are pictures where the phone draws them, and chips with kind and size otherwise", () => {
		const shot = attached("att-2", "shot.png", "image/png", bytesOf(9, PNG));
		const large = { ...attached("att-3", "poster.png", "image/png", PLAN), bytes: MAX_CHAT_IMAGE_BYTES + 1 };
		const drawing = attached("att-4", "flow.svg", "image/svg+xml", bytesOf(2048));
		const unnamed = attached("att-5", "LICENSE", "text/plain", bytesOf(12));
		const files = filesOf();
		const all = message(plan, shot, large, drawing, unnamed);
		expect(files.pictures(all)).toEqual([
			{ record: 4, index: 1, media_type: "image/png", byte_size: 9, label: "shot.png" },
		]);
		const chips = files.others(all).map((item) => [
			item.querySelector(".chat__file-name")?.textContent,
			chipOf(item).detail(),
		]);
		expect(chips).toEqual([
			["plan.pdf", "PDF · 200KB"],
			["poster.png", "PNG · 10MB"],
			["flow.svg", "SVG · 2KB"],
			["LICENSE", "12B"],
		]);
		expect(query).not.toHaveBeenCalled();
	});

	it("open whole in the phone's viewer, read in few parts that say how far it is", async () => {
		const bytes = bytesOf(5 * MIB);
		const video = attached("att-6", "demo.mp4", "video/mp4", bytes);
		keeping(video, bytes);
		const files = filesOf();
		const chip = chipOf(files.others(message(video))[0]);
		const said: (string | null | undefined)[] = [];
		changed.mockImplementation(() => said.push(chip.detail()));
		await tap(chip);
		expect(query.mock.calls.map(([asked]) => asked)).toEqual(
			[0, 2 * MIB, 4 * MIB].map((offset) => ({
				read: "file",
				conversation: "cnv-1",
				seq: 4,
				attachment: "att-6",
				offset,
				limit: 2 * MIB,
			})),
		);
		expect(show).toHaveBeenCalledTimes(1);
		const shown = show.mock.calls[0]?.[0];
		expect([shown?.name, shown?.mediaType]).toEqual(["demo.mp4", "video/mp4"]);
		expect(shown?.dataB64 === bytesToBase64(bytes)).toBe(true);
		expect(said).toEqual([
			t("talk.file.opening"),
			t("talk.file.openingPart", { percent: 40 }),
			t("talk.file.openingPart", { percent: 80 }),
			"MP4 · 5MB",
		]);
	});

	it("are read once however often they are tapped, and say the same on a chip drawn again", async () => {
		let answer: (outcome: PersonalOutcome) => void = () => {};
		query.mockImplementation(() => new Promise((resolve) => { answer = resolve; }));
		const files = filesOf();
		const first = chipOf(files.others(message(plan))[0]);
		first.button.click();
		first.button.click();
		const again = chipOf(files.others(message(plan))[0]);
		again.button.click();
		expect(again.detail()).toBe(t("talk.file.opening"));
		expect(query).toHaveBeenCalledTimes(1);
		answer({ result: { file: plan, data: bytesToBase64(PLAN), more: false } });
		await vi.waitFor(() => expect(again.detail()).toBe("PDF · 200KB"));
		expect(show).toHaveBeenCalledTimes(1);
	});

	it("say why they did not open, and open at the next tap", async () => {
		const answers: [PersonalOutcome | Error, string][] = [
			[new Error("no route"), "talk.unreachable"],
			[{ failed: "unavailable" }, "talk.unreachable"],
			[{ failed: "invalid_request" }, "talk.file.update"],
			[{ result: { refused: { refused: "not_found" } } }, "talk.file.gone"],
			[{ result: { refused: { refused: "denied" } } }, "talk.file.notOpened"],
			// Not the bytes its message says.
			[{ result: { file: plan, data: bytesToBase64(bytesOf(200 * 1024, [1])), more: false } }, "talk.file.notOpened"],
		];
		const files = filesOf();
		const chip = chipOf(files.others(message(plan))[0]);
		for (const [answer, why] of answers) {
			query.mockReset();
			if (answer instanceof Error) query.mockRejectedValue(answer);
			else query.mockResolvedValue(answer);
			await tap(chip);
			expect(chip.detail()).toBe(t(why, { computer: "Laptop" }));
		}
		expect(show).not.toHaveBeenCalled();

		keeping(plan, PLAN);
		for (const [error, why] of [["no_app", "talk.file.noApp"], ["disk full", "talk.file.notOpened"]] as const) {
			show.mockRejectedValueOnce(error);
			await tap(chip);
			expect(chip.detail()).toBe(t(why));
		}
		await tap(chip);
		expect(chip.detail()).toBe("PDF · 200KB");
	});

	it("do not open once the person left the conversation", async () => {
		keeping(plan, PLAN);
		const files = filesOf();
		chipOf(files.others(message(plan))[0]).button.click();
		files.dispose();
		await vi.waitFor(() => expect(query).toHaveBeenCalled());
		await new Promise((resolve) => setTimeout(resolve, 20));
		expect(show).not.toHaveBeenCalled();
	});

	it("show as pictures only when their bytes are one", async () => {
		const bytes = bytesOf(64, PNG);
		const shot = attached("att-2", "shot.png", "image/png", bytes);
		const files = filesOf();
		const [picture] = files.pictures(message(shot));
		if (!picture) throw new Error("no picture");
		keeping(shot, bytes);
		expect(await files.ask("cnv-1", picture)).toEqual({
			outcome: "image",
			media_type: "image/png",
			data_b64: bytesToBase64(bytes),
		});
		query.mockResolvedValue({ failed: "unavailable" });
		expect(await files.ask("cnv-1", picture)).toEqual({ outcome: "refused" });
		query.mockResolvedValue({ failed: "invalid_request" });
		expect(await files.ask("cnv-1", picture)).toEqual({ outcome: "unavailable" });

		const page = bytesOf(64, [0x3c, 0x68]);
		const posing = attached("att-7", "page.png", "image/png", page);
		keeping(posing, page);
		const [other] = files.pictures(message(posing));
		if (!other) throw new Error("no picture");
		expect(await files.ask("cnv-1", other)).toEqual({ outcome: "unavailable" });
		expect(await files.ask("cnv-1", { record: 9, index: 0 })).toEqual({ outcome: "unavailable" });
	});
});
