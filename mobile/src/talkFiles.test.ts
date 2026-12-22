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
	const copyText = vi.fn(async () => true);

	const filesOf = () =>
		createTalkFiles({ conversation: "cnv-1", computer: "Laptop", query, show, changed, copyText });
	/** A computer that keeps `bytes` as `file`, `most` of them an answer. */
	const keeping = (file: TeamAttachment, bytes: Uint8Array, most = 2 * MIB) =>
		query.mockImplementation(async (asked) => {
			if (asked.read !== "file") throw new Error("no file was asked for");
			const part = bytes.subarray(asked.offset, asked.offset + Math.min(asked.limit, most));
			const more = asked.offset + part.length < bytes.length;
			return { result: { schemaVersion: 1, file, data: bytesToBase64(part), more } };
		});
	/** A file's chip: the item itself, or the one a text file holds until its
	 * first lines are there. */
	const chipOf = (item: HTMLElement | undefined) => {
		const chip = item?.matches("button") ? item : (item?.querySelector("button") ?? undefined);
		return {
			button: chip as HTMLButtonElement,
			detail: () => chip?.querySelector(".chat__file-detail")?.textContent,
		};
	};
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
		const unnamed = attached("att-5", "LICENSE", "application/octet-stream", bytesOf(12));
		const files = filesOf();
		const all = message(plan, shot, large, drawing, unnamed);
		expect(files.pictures(all)).toEqual([
			{ record: 4, index: 1, media_type: "image/png", byte_size: 9, label: "shot.png", file: "att-2" },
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
		const video = attached("att-6", "demo.mp4", "application/octet-stream", bytes);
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
		expect([shown?.name, shown?.mediaType]).toEqual(["demo.mp4", "application/octet-stream"]);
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
			[{ failed: "remote_unsupported" }, "talk.file.server"],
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

	/** A computer whose answers wait until `next` lets the oldest go. */
	const answeringLater = (kept: ReadonlyMap<string, Uint8Array>, all: readonly TeamAttachment[]) => {
		const waiting: (() => void)[] = [];
		query.mockImplementation((asked) => {
			if (asked.read !== "file") throw new Error("no file was asked for");
			const bytes = kept.get(asked.attachment)!;
			const data = bytesToBase64(bytes.subarray(asked.offset, asked.offset + asked.limit));
			const file = all.find(({ id }) => id === asked.attachment);
			const more = asked.offset + asked.limit < bytes.length;
			return new Promise((resolve) => waiting.push(() => resolve({ result: { file, data, more } })));
		});
		return async () => {
			waiting.shift()?.();
			await new Promise((resolve) => setTimeout(resolve, 5));
		};
	};

	it("open one at a time: the one tapped last", async () => {
		const bytes = bytesOf(5 * MIB);
		const trace = attached("att-8", "trace.bin", "application/octet-stream", bytes);
		const next = answeringLater(new Map([["att-8", bytes], ["att-1", PLAN]]), [trace, plan]);
		const files = filesOf();
		const [large, small] = files.others(message(trace, plan)).map(chipOf);
		large?.button.click();
		small?.button.click();
		expect([large?.detail(), small?.detail()]).toEqual(["BIN · 5MB", t("talk.file.opening")]);
		await next();
		await next();
		await vi.waitFor(() => expect(show).toHaveBeenCalledTimes(1));
		expect(show.mock.calls[0]?.[0].name).toBe("plan.pdf");
		// The rest of the large one was not asked for.
		expect(query).toHaveBeenCalledTimes(2);
		expect([large?.detail(), small?.detail()]).toEqual(["BIN · 5MB", "PDF · 200KB"]);
	});

	it("take no other tap while the viewer is coming up", async () => {
		const bytes = bytesOf(64);
		const notes = attached("att-9", "notes.md", "text/plain", bytes);
		keeping(plan, PLAN);
		let up = () => {};
		show.mockImplementationOnce(() => new Promise((resolve) => (up = resolve)));
		const [first, second] = filesOf().others(message(plan, notes)).map(chipOf);
		first?.button.click();
		await vi.waitFor(() => expect(show).toHaveBeenCalledTimes(1));
		query.mockClear();
		second?.button.click();
		expect(query).not.toHaveBeenCalled();
		expect([first?.detail(), second?.detail()]).toEqual([t("talk.file.opening"), "MD · 64B"]);
		up();
		await vi.waitFor(() => expect(first?.detail()).toBe("PDF · 200KB"));
		keeping(notes, bytes);
		second?.button.click();
		await vi.waitFor(() => expect(show).toHaveBeenCalledTimes(2));
	});

	it("are not read on, and do not open, once the person left the conversation", async () => {
		const bytes = bytesOf(5 * MIB);
		const trace = attached("att-8", "trace.bin", "application/octet-stream", bytes);
		const next = answeringLater(new Map([["att-8", bytes], ["att-1", PLAN]]), [trace, plan]);
		for (const file of [trace, plan]) {
			query.mockClear();
			const files = filesOf();
			chipOf(files.others(message(file))[0]).button.click();
			files.dispose();
			await next();
			expect(query).toHaveBeenCalledTimes(1);
		}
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
		// In its place stands the chip that says why, and opens it once it can.
		const chip = chipOf(files.unshown(picture));
		expect(chip.detail()).toBe(t("talk.file.update", { computer: "Laptop" }));
		keeping(shot, bytes);
		await tap(chip);
		expect(show).toHaveBeenCalledTimes(1);
		expect(chip.detail()).toBe("PNG · 64B");

		const page = bytesOf(64, [0x3c, 0x68]);
		const posing = attached("att-7", "page.png", "image/png", page);
		keeping(posing, page);
		const [other] = files.pictures(message(posing));
		if (!other) throw new Error("no picture");
		expect(await files.ask("cnv-1", other)).toEqual({ outcome: "unavailable" });
		expect(await files.ask("cnv-1", { record: 9, index: 0 })).toEqual({ outcome: "unavailable" });
	});

	describe("a text file", () => {
		const encode = (text: string) => new TextEncoder().encode(text);
		const lines = (count: number) => Array.from({ length: count }, (_, at) => `line ${at + 1}`).join("\n");
		const card = async (item: HTMLElement) => {
			await vi.waitFor(() => expect(item.querySelector(".chat__text")).not.toBeNull());
			return item.querySelector(".chat__text") as HTMLElement;
		};

		it("shows its first lines under its chip, read in one question of 64 KB", async () => {
			const bytes = encode(lines(30));
			const log = attached("att-6", "build.log", "text/plain", bytes);
			keeping(log, bytes);
			const files = filesOf();
			const shown = await card(files.others(message(log))[0]);
			expect(query).toHaveBeenCalledTimes(1);
			expect(query).toHaveBeenCalledWith({ read: "file", conversation: "cnv-1", seq: 4, attachment: "att-6", offset: 0, limit: 64 * 1024 });
			const pre = shown.querySelector(".chat__text-pre")?.textContent;
			expect(pre).toContain("line 6");
			expect(pre).not.toContain("line 7");
			expect(changed).toHaveBeenCalled();
			// Drawn again, it is the card at once, read no more.
			expect(files.others(message(log))[0].classList.contains("chat__text")).toBe(true);
			expect(query).toHaveBeenCalledTimes(1);
		});

		it("reads Markdown as the chat does, and HTML as the text it is", async () => {
			const notes = encode("# Plan\n\n**Ship** it.\n\n<b>raw</b> <script>alert(1)</script>\n");
			const file = attached("att-7", "notes.md", "text/plain", notes);
			keeping(file, notes);
			const shown = await card(filesOf().others(message(file))[0]);
			const body = shown.querySelector(".chat__text-lines") as HTMLElement;
			expect([...body.querySelectorAll("strong")].map((each) => each.textContent)).toContain("Ship");
			expect(body.querySelector("script, b")).toBeNull();
			expect(body.textContent).toContain("<script>alert(1)</script>");
			expect(shown.querySelector(".chat__text-more")).toBeNull();
		});

		it("has Show more where there is more, which opens all of it in the phone's viewer", async () => {
			const bytes = encode(lines(30));
			const log = attached("att-8", "build.log", "text/plain", bytes);
			keeping(log, bytes);
			const shown = await card(filesOf().others(message(log))[0]);
			(shown.querySelector(".chat__text-more") as HTMLButtonElement).click();
			await vi.waitFor(() => expect(show).toHaveBeenCalledTimes(1));
			expect(show).toHaveBeenCalledWith({ name: "build.log", mediaType: "text/plain", dataB64: bytesToBase64(bytes) });
		});

		it("keeps HTML files as a clean chip without raw source lines and opens them whole on tap", async () => {
			const html = encode("<!doctype html><html><body><h1>Daily Report</h1></body></html>");
			const page = attached("att-html", "report.html", "text/plain", html);
			const shortPage = attached("att-htm", "INDEX.HTM", "text/plain", html);
			keeping(page, html);
			const files = filesOf();
			const items = files.others(message(page, shortPage));
			expect(query).not.toHaveBeenCalled();
			expect(items.map((item) => [item.querySelector(".chat__file-name")?.textContent, chipOf(item).detail()])).toEqual([
				["report.html", `HTML · ${html.length}B`],
				["INDEX.HTM", `HTM · ${html.length}B`],
			]);
			expect(items[0]?.classList.contains("chat__text")).toBe(false);
			expect(items[0]?.querySelector(".chat__text-pre")).toBeNull();

			await tap(chipOf(items[0]));
			expect(show).toHaveBeenCalledWith({
				name: "report.html",
				mediaType: "text/plain",
				dataB64: bytesToBase64(html),
			});
		});

		it("stays a chip where its first bytes are not text, or cannot be read", async () => {
			const binary = attached("att-9", "data.txt", "text/plain", bytesOf(40));
			keeping(binary, bytesOf(40));
			const item = filesOf().others(message(binary))[0];
			await vi.waitFor(() => expect(query).toHaveBeenCalledTimes(1));
			await new Promise((resolve) => setTimeout(resolve, 0));
			expect(item.querySelector(".chat__text")).toBeNull();
			expect(item.querySelector(".chat__file-name")?.textContent).toBe("data.txt");
			query.mockReset().mockResolvedValue({ failed: "unavailable" } as PersonalOutcome);
			const away = attached("att-10", "away.md", "text/plain", encode("# Away"));
			const files = filesOf();
			files.others(message(away));
			await vi.waitFor(() => expect(query).toHaveBeenCalledTimes(1));
			await new Promise((resolve) => setTimeout(resolve, 0));
			// A computer away is asked again the next time the file is drawn.
			files.others(message(away));
			expect(query).toHaveBeenCalledTimes(2);
		});
	});
});
