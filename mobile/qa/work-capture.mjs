// Captures of the phone's Work list for #3089: `node mobile/qa/work-capture.mjs
// [--root <checkout>] [--out <dir>] [--prefix <name>] [name=page ...]` from
// the repository root, after `pnpm install` in the root and in mobile/. Serves
// `<checkout>/mobile/qa` (this checkout by default) with the safe-area insets
// mapped to CSS variables and shoots each scene in Playwright's WebKit, dark,
// at 390 and 320 px, in English and Korean, into output/playwright/3089/shots.
// Set CHROMIUM_PATH to a local Chromium executable to use it instead.
// With no scenes named, it shoots the Work list's (`work.html`); a bare name
// picks one of those.
// `--pairs <before> <after>` instead lays two shots of each size and language
// side by side, as `pair-<after>-<size>-<lang>.png`.
import { existsSync, mkdirSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { chromium, webkit } from "@playwright/test";

const here = dirname(fileURLToPath(import.meta.url));
const repo = join(here, "../..");
const args = process.argv.slice(2);
const option = (name) => {
	const at = args.indexOf(name);
	if (at < 0) return undefined;
	const [value] = args.splice(at, 2).slice(1);
	return value;
};
const root = resolve(option("--root") ?? repo);
const out = resolve(option("--out") ?? join(repo, "output/playwright/3089/shots"));
const prefix = option("--prefix") ?? "";
const pairsAt = args.indexOf("--pairs");
const pairs = pairsAt < 0 ? undefined : args.splice(pairsAt, 3).slice(1);
const WORK = [
	["list", "work.html"],
	["first", "work.html?scene=first"],
	["unconfirmed", "work.html?scene=unconfirmed"],
	["finished", "work.html?scene=finished"],
	["finished-open", "work.html?scene=finished&open"],
	["finished-light", "work.html?scene=finished&light"],
	["finished-light-open", "work.html?scene=finished&light&open"],
	["queue", "work.html?scene=queue"],
	["queue-attention", "work.html?scene=queue-attention"],
	["queue-open", "work.html?scene=queue-attention&open"],
	["queue-multi", "work.html?scene=queue-multi&open"],
	["queue-detail", "work.html?scene=queue-detail"],
	["queue-detail-limit", "work.html?scene=queue-detail-limit"],
	["queue-detail-away", "work.html?scene=queue-detail-away"],
	["search", "work.html?scene=search"],
	["search-waiting", "work.html?scene=search&scope=waiting"],
	["search-words", "work.html?scene=search&search=login"],
	["servers", "work.html?scene=servers"],
	["computers", "work.html?scene=computers"],
	["some", "work.html?scene=some"],
	["some-long", "work.html?scene=some&away=gpu-runner-eu-west-1.corp.example"],
	["some-down", "work.html?scene=some&down=laptop"],
	["computers-down", "work.html?scene=computers&down=laptop"],
	["computers-long", "work.html?scene=computers&away=gpu-runner-eu-west-1.corp.example"],
	["open", "work.html?scene=open"],
	["incoming", "work.html?scene=incoming"],
	["incoming-plain", "work.html?scene=incoming-plain"],
	["incoming-approval", "work.html?scene=incoming-approval"],
	["incoming-terminal", "work.html?scene=incoming-terminal"],
	["incoming-question", "work.html?scene=incoming-question"],
	["incoming-long", "work.html?scene=incoming-long"],
	["pr-menu", "home.html?menu=qa-1&at=qa-1&follow=off&pr=failed"],
	["pr-menu-largest", "home.html?menu=qa-1&at=qa-1&follow=off&pr=failed&text=largest"],
];
// `name=page` names a scene; a bare name picks the Work list's by name.
const named = args.filter((arg) => arg.includes("=")).map((arg) => [arg.slice(0, arg.indexOf("=")), arg.slice(arg.indexOf("=") + 1)]);
const picked = args.filter((arg) => !arg.includes("="));
const SCENES = [...named, ...WORK.filter(([name]) => picked.includes(name))];
if (!args.length) SCENES.push(...WORK);
const DEVICES = {
	390: { width: 390, height: 844, top: 47, bottom: 34 },
	320: { width: 320, height: 568, top: 20, bottom: 0 },
};
mkdirSync(out, { recursive: true });
const browser = process.env.CHROMIUM_PATH
	? await chromium.launch({ executablePath: process.env.CHROMIUM_PATH })
	: await webkit.launch();

/** Two shots of each size and language, side by side under their names. */
async function pair(before, after) {
	for (const [size, device] of Object.entries(DEVICES)) {
		const gap = 24;
		const pad = 20;
		const context = await browser.newContext({
			viewport: { width: pad * 2 + device.width * 2 + gap, height: pad * 2 + 28 + device.height },
			deviceScaleFactor: 2,
			colorScheme: "dark",
		});
		for (const lang of ["en", "ko"]) {
			const files = [before, after].map((name) => join(out, `${name}-${size}-${lang}.png`));
			if (!files.every(existsSync)) continue;
			const shot = (file) => `data:image/png;base64,${readFileSync(file).toString("base64")}`;
			const column = (label, file) =>
				`<div class="col"><div class="label">${label}</div><img src="${shot(file)}"></div>`;
			const page = await context.newPage();
			await page.setContent(`<!doctype html><meta charset="utf-8"><style>
				*{box-sizing:border-box;margin:0}
				body{padding:${pad}px;background:#121212;color:#a1a1aa;font:500 13px/20px -apple-system,sans-serif}
				.grid{display:flex;gap:${gap}px}.col{display:flex;flex-direction:column;gap:8px}
				img{width:${device.width}px;height:${device.height}px;border:1px solid #ffffff1f;border-radius:${size === "390" ? 28 : 12}px}
			</style><div class="grid">${column("Before", files[0])}${column("After", files[1])}</div>`);
			const file = join(out, `pair-${after}-${size}-${lang}.png`);
			await page.screenshot({ path: file });
			await page.close();
			console.log(file);
		}
		await context.close();
	}
}

if (pairs) {
	await pair(pairs[0], pairs[1]);
	await browser.close();
	process.exit(0);
}

const { createServer } = await import(join(root, "mobile/node_modules/vite/dist/node/index.js"));
const server = await createServer({
	configFile: false,
	root: join(root, "mobile/qa"),
	cacheDir: join(out, "..", ".vite", prefix || "after"),
	resolve: { alias: { "@": join(root, "src") } },
	server: { port: 0, host: "127.0.0.1", hmr: false, fs: { allow: [root] } },
	plugins: [
		{
			name: "qa-safe-area",
			enforce: "pre",
			transform(code, id) {
				if (!/\.css(\?|$)/.test(id)) return undefined;
				return code.replace(/env\(safe-area-inset-(top|right|bottom|left)(?:, 0px)?\)/g, "var(--qa-safe-$1, 0px)");
			},
		},
	],
	logLevel: "warn",
});
await server.listen();
const base = server.resolvedUrls.local[0].replace(/\/$/, "");
const errors = [];
try {
	for (const [size, device] of Object.entries(DEVICES)) {
		for (const lang of ["en", "ko"]) {
			const context = await browser.newContext({
				viewport: { width: device.width, height: device.height },
				deviceScaleFactor: 2,
				reducedMotion: "reduce",
				colorScheme: "dark",
				locale: lang === "ko" ? "ko-KR" : "en-US",
			});
			for (const [name, path] of SCENES) {
				const file = join(out, `${prefix}${name}-${size}-${lang}.png`);
				const page = await context.newPage();
				page.on("pageerror", (error) => errors.push(`${file}: ${error.message}`));
				// A menu measures the safe area when it opens, before page.goto resolves.
				await page.addInitScript(({ top, bottom }) => {
					document.addEventListener("readystatechange", () => {
						document.documentElement.style.setProperty("--qa-safe-top", `${top}px`);
						document.documentElement.style.setProperty("--qa-safe-bottom", `${bottom}px`);
					}, { once: true });
				}, device);
				const url = `${base}/${path}${path.includes("?") ? "&" : "?"}lang=${lang}`;
				for (let attempt = 0; ; attempt++) {
					await page.goto(url);
					try {
						await page.waitForSelector(".home__body, .agent-chat-screen .chat__row, .session__header, .account-sheet, .new-agent", { timeout: 20_000, state: "attached" });
						break;
					} catch (error) {
						if (attempt >= 3) throw error;
					}
				}
				// The phone around the page: its status bar and home indicator.
				await page.evaluate(({ top, bottom }) => {
					const bar = document.createElement("div");
					bar.className = top > 24 ? "qa-status" : "qa-status qa-status--small";
					bar.innerHTML =
						'<span>9:41</span><span class="qa-status__icons"><svg width="18" height="12" viewBox="0 0 18 12"><rect x="0" y="8" width="3" height="4" rx="1"/><rect x="5" y="5.5" width="3" height="6.5" rx="1"/><rect x="10" y="3" width="3" height="9" rx="1"/><rect x="15" y="0" width="3" height="12" rx="1"/></svg><svg width="26" height="12" viewBox="0 0 26 12"><rect x="0.5" y="0.5" width="22" height="11" rx="3.5" fill="none" stroke="currentColor" opacity="0.4"/><rect x="2" y="2" width="16" height="8" rx="2"/><rect x="24" y="4" width="1.5" height="4" rx="0.75" opacity="0.4"/></svg></span>';
					document.body.append(bar);
					if (bottom > 0) document.body.append(Object.assign(document.createElement("div"), { className: "qa-home" }));
				}, device);
				if (path.includes("scene=finished")) {
					const group = page.locator('[data-group="finished"]');
					await group.waitFor({ timeout: 3000 });
					const open = path.includes("&open");
					if ((await group.getAttribute("aria-expanded")) !== String(open)) throw new Error("Wrong Finished state");
					await page.locator('[data-list="finished"]').waitFor({ state: open ? "visible" : "hidden" });
					if (open && await page.locator('[data-list="finished"] .work-row').count() !== 3)
						throw new Error("Expected three confirmed agents");
					await page.locator(".home__body").evaluate((body) => { body.scrollTop = body.scrollHeight; });
				}
				if (path.includes("pr=failed")) {
					const link = page.getByRole("menuitem", { name: lang === "ko" ? "PR #42 검사 실패" : "PR #42 checks failed" });
					await link.evaluate((item) => {
						const follow = item.nextElementSibling;
						if (follow?.getAttribute("role") !== "menuitemcheckbox")
							throw new Error("Expected the follow switch below the pull request");
						const card = item.parentElement;
						card.scrollTop = item.offsetTop - (card.clientHeight - item.offsetHeight - follow.offsetHeight) / 2;
					}, undefined, { timeout: 3000 });
				}
				await page.waitForTimeout(1200);
				await page.screenshot({ path: file });
				await page.close();
				console.log(file);
			}
			await context.close();
		}
	}
} finally {
	await browser.close();
	await server.close();
}
if (errors.length) {
	console.log(`page errors:\n${errors.join("\n")}`);
	process.exitCode = 1;
}
