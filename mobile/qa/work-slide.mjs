// The Work list's slide, frame by frame, in Playwright's WebKit (#4991):
// `node mobile/qa/work-slide.mjs`, after `pnpm install` here and in mobile/. Drags the list open and shut over a
// conversation with pictures and a wide table, and over a terminal, and compares
// the frames around both ends: the last at rest with the first of the drag, and
// the last of the slide with the first two after it. Headless and disposable, on
// the demo transport. Prints the share of pixels that differ and the elements
// built or taken away; the frames go to DURE_SLIDE_QA_OUTPUT. `--report`
// measures without failing, to compare an earlier version.
import assert from "node:assert/strict";
import { mkdir, mkdtemp, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { webkit } from "@playwright/test";

const mobile = fileURLToPath(new URL("..", import.meta.url));
const output = process.env.DURE_SLIDE_QA_OUTPUT ?? await mkdtemp(join(tmpdir(), "dure-slide-qa-"));
await mkdir(output, { recursive: true });
const report = process.argv.includes("--report");
process.env.VITE_DURE_DEMO = "1";
const { createServer } = await import(join(mobile, "node_modules/vite/dist/node/index.js"));
const server = await createServer({
	configFile: join(mobile, "qa/vite.config.ts"),
	cacheDir: join(output, ".vite"),
	server: { port: 0, strictPort: false, host: "127.0.0.1", hmr: false },
	logLevel: "error",
});
await server.listen();
const browser = await webkit.launch();
const rows = [];
const errors = [];
try {
	const context = await browser.newContext({ viewport: { width: 390, height: 844 }, deviceScaleFactor: 2, colorScheme: "dark", locale: "en-US" });
	const page = await context.newPage();
	page.on("pageerror", (error) => errors.push(error.message));
	const compare = await context.newPage();
	const url = `${server.resolvedUrls.local[0]}slide.html`;

	/** The share of pixels, in percent, that two shots differ in; `shift`: the
	 * second is moved right by so many CSS pixels, and only what both show counts. */
	const differ = (before, after, shift = 0) => compare.evaluate(async ([a, b, by]) => {
		const read = async (data) => {
			const image = new Image();
			image.src = `data:image/png;base64,${data}`;
			await image.decode();
			const canvas = Object.assign(document.createElement("canvas"), { width: image.width, height: image.height });
			const context = canvas.getContext("2d");
			context.drawImage(image, 0, 0);
			return context.getImageData(0, 0, image.width, image.height);
		};
		const [one, two] = [await read(a), await read(b)];
		let changed = 0;
		for (let y = 0; y < one.height; y++) for (let x = 0; x < one.width - by; x++) {
			const [p, q] = [(y * one.width + x) * 4, (y * one.width + x + by) * 4];
			if ([0, 1, 2].some((c) => Math.abs(one.data[p + c] - two.data[q + c]) > 8)) changed++;
		}
		return Math.round((changed / ((one.width - by) * one.height)) * 1e4) / 100;
	}, [before, after, shift * 2]);
	const shot = async (name) => {
		// A spinner turns on its own: every shot has it at the same place.
		await page.evaluate(() => {
			for (const motion of document.getAnimations()) if (motion.effect.getComputedTiming().endTime === Number.POSITIVE_INFINITY) {
				motion.pause();
				motion.currentTime = 0;
			}
		});
		const data = await page.screenshot({ animations: "allow", caret: "hide" });
		await writeFile(join(output, `${name}.png`), data);
		return data.toString("base64");
	};
	const touch = (type, x) => page.evaluate(([type, x]) => {
		if (type === "touchstart") window.slideTarget = document.elementFromPoint(x, 420);
		const event = new Event(type, { bubbles: true, cancelable: true });
		const point = [{ identifier: 1, clientX: x, clientY: 420 }];
		Object.defineProperties(event, { touches: { value: type === "touchend" ? [] : point }, changedTouches: { value: point } });
		window.slideTarget.dispatchEvent(event);
	}, [type, x]);
	/** Where the page's edge stands. */
	const edge = () => page.evaluate(() => document.querySelector(".workspace__detail > *:not(.workspace__empty)").getBoundingClientRect().left);

	/** One drag, `way`: "open" the list, or "shut" it onto the conversation.
	 * `how`: slow, a flick, or taken back. */
	async function slide(what, way, how) {
		const name = `${what}-${way}-${how}`;
		const sign = way === "open" ? 1 : -1;
		const from = way === "open" ? 60 : 360;
		const rest = await shot(`${name}-0-rest`);
		const at = await edge();
		await touch("touchstart", from);
		await touch("touchmove", from + sign * 11);
		const moved = (await edge()) - at;
		const first = await shot(`${name}-1-first`);
		if (how === "slow" || how === "back") for (const dx of [60, 120, 180]) {
			await touch("touchmove", from + sign * dx);
			await page.waitForTimeout(40);
		}
		if (how === "slow") await shot(`${name}-1-middle`);
		if (how === "back") for (const dx of [120, 40]) {
			await touch("touchmove", from + sign * dx);
			await page.waitForTimeout(40);
		}
		if (how === "flick") await touch("touchmove", from + sign * 70);
		await touch("touchend", from + sign * (how === "back" ? 30 : how === "flick" ? 90 : 185));
		// Hold the slide's own last frame.
		await page.evaluate(() => {
			window.moves = () => document.getAnimations().filter((motion) => motion.effect.getComputedTiming().endTime !== Number.POSITIVE_INFINITY);
			window.slideMotion = window.moves();
			for (const motion of window.slideMotion) {
				motion.pause();
				motion.currentTime = Number(motion.effect.getComputedTiming().endTime) - 0.01;
			}
		});
		const last = await shot(`${name}-2-last`);
		const built = await page.evaluate(async () => {
			const seen = { added: 0, removed: 0 };
			const count = (nodes) => [...nodes].reduce((sum, node) => sum + (node instanceof Element ? 1 + node.querySelectorAll("*").length : 0), 0);
			const watch = new MutationObserver((records) => {
				for (const { addedNodes, removedNodes } of records) {
					seen.added += count(addedNodes);
					seen.removed += count(removedNodes);
				}
			});
			watch.observe(document.querySelector("#root"), { childList: true, subtree: true });
			for (const motion of window.slideMotion) motion.finish();
			await Promise.all(window.slideMotion.map((motion) => motion.finished));
			for (let turn = 0; turn < 20; turn++) await Promise.resolve();
			// What starts to move once the slide is over, held at its first frame.
			window.afterMotion = window.moves();
			for (const motion of window.afterMotion) { motion.pause(); motion.currentTime = 0; }
			watch.disconnect();
			// The first frame drawn: what measures the new layout has run by then.
			await new Promise((resolve) => requestAnimationFrame(() => setTimeout(resolve)));
			return { ...seen, motions: window.afterMotion.map(({ transitionProperty, animationName }) => transitionProperty ?? animationName) };
		});
		const after = await shot(`${name}-3-after`);
		await page.evaluate(() => { for (const motion of window.afterMotion) motion.play(); });
		await page.waitForTimeout(500);
		const stays = await shot(`${name}-4-stays`);
		const row = {
			what, way, how, moved: Math.round(moved * 100) / 100,
			"rest-first": await differ(rest, first, way === "open" ? Math.round(moved) : 0),
			"last-after": await differ(last, after), "after-stays": await differ(after, stays),
			added: built.added, removed: built.removed, motions: built.motions.join(" "),
		};
		rows.push(row);
		console.log(JSON.stringify(row));
	}

	for (const what of ["talk", "terminal"]) {
		await page.goto(url);
		await page.evaluate(() => localStorage.removeItem("dure.work.lastConversation"));
		await page.reload();
		await page.locator(".work-row__open").filter({ hasText: what === "talk" ? "login-fix" : "zsh" }).first().click();
		if (what === "talk") {
			await page.locator(".talk .chat__row").nth(11).waitFor();
			await page.waitForFunction(() => {
				const images = [...document.querySelectorAll(".talk .chat__messages img")];
				return images.length >= 1 && images.every((image) => image.complete);
			});
			await page.locator(".talk .chat__scroll").evaluate((scroll) => { scroll.scrollTop = scroll.scrollHeight / 2; });
		} else await page.locator(".session__terminal .terminal-viewport-row").first().waitFor();
		await page.waitForTimeout(800);
		for (const how of ["back", "slow", "flick"]) for (const way of ["open", "shut"]) {
			// A drag taken back shows the same screen again: open the list between the two.
			if (how === "back" && way === "shut") {
				await page.locator(".list-back").click();
				await page.waitForTimeout(500);
			}
			await slide(what, way, how);
			if (how === "back" && way === "shut") {
				await page.locator(".workspace__peek").click();
				await page.waitForTimeout(1000);
			}
		}
	}
} catch (error) {
	for (const page of browser.contexts()[0]?.pages().slice(0, 1) ?? []) await page.screenshot({ path: join(output, "failure.png") });
	throw error;
} finally {
	await writeFile(join(output, "frames.json"), JSON.stringify(rows, null, 2));
	await browser.close();
	await server.close();
	console.log(`Frames: ${output}`);
}
assert.deepEqual(errors, []);
if (!report) for (const row of rows) {
	const name = `${row.what}-${row.way}-${row.how}`;
	assert.equal(Math.abs(row.moved), 1, `${name}: the page starts from where it stood`);
	// Closing, the page has moved by its first pixel over the list.
	assert.ok(row["rest-first"] <= (row.way === "open" ? 0.1 : 2), `${name}: the first frame of the drag`);
	// A terminal attached again says so in one line of its header.
	assert.ok(row["last-after"] <= 0.3 && row["after-stays"] <= 0.3, `${name}: the frames after the slide`);
	assert.equal(row.motions, "", `${name}: nothing moves on after the slide`);
}
