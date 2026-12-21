// Captures for #3089: `node mobile/qa/work-first-capture.mjs [filter]` from the
// repository root (run `pnpm install` in the root and in mobile/ first). Serves
// mobile/qa with the safe-area insets mapped to CSS variables, then shoots
// every scene in Playwright's WebKit into output/playwright/3089/shots.
import { mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { webkit } from "@playwright/test";

const here = dirname(fileURLToPath(import.meta.url));
const repo = join(here, "../..");
const work = join(repo, "output/playwright/3089");
const { createServer } = await import(join(repo, "mobile/node_modules/vite/dist/node/index.js"));

const safeArea = {
	name: "qa-safe-area",
	enforce: "pre",
	transform(code, id) {
		if (!/\.css(\?|$)/.test(id)) return undefined;
		return code.replace(/env\(safe-area-inset-(top|right|bottom|left)\)/g, "var(--qa-safe-$1, 0px)");
	},
};
const server = await createServer({
	configFile: false,
	root: join(repo, "mobile/qa"),
	cacheDir: join(work, ".vite"),
	resolve: { alias: { "@": join(repo, "src") } },
	server: { port: 0, host: "127.0.0.1", hmr: false, fs: { allow: [repo] } },
	plugins: [safeArea],
	logLevel: "warn",
});
await server.listen();
const base = server.resolvedUrls.local[0].replace(/\/$/, "");

const DEVICES = { 390: { width: 390, height: 844, top: 47, bottom: 34 }, 320: { width: 320, height: 568, top: 20, bottom: 0 } };
const SCENES = [
	["before-home", "home.html?talks=few"],
	["before-sheet", "home.html?talks=few", ".home__view-options"],
	["before-chat", "work-first.html?variant=before"],
	["a-list", "work-first.html?variant=a&scene=list"],
	["a-chat", "work-first.html?variant=a&scene=chat"],
	["a-sheet", "work-first.html?variant=a&scene=sheet"],
	["b-list", "work-first.html?variant=b&scene=list"],
	["b-chat", "work-first.html?variant=b&scene=chat"],
	["b-sheet", "work-first.html?variant=b&scene=sheet"],
	["b-settings", "work-first.html?variant=b&scene=settings"],
];
const filter = process.argv[2] ?? "";
const out = join(work, "shots");
mkdirSync(out, { recursive: true });
const browser = await webkit.launch();
const errors = [];
try {
	for (const [width, d] of Object.entries(DEVICES)) {
		for (const lang of ["en", "ko"]) {
			const context = await browser.newContext({
				viewport: { width: d.width, height: d.height },
				deviceScaleFactor: 2,
				reducedMotion: "reduce",
				colorScheme: "dark",
				locale: lang === "ko" ? "ko-KR" : "en-US",
			});
			for (const [name, path, click] of SCENES) {
				const file = `${name}-${width}-${lang}.png`;
				if (filter && !file.includes(filter)) continue;
				const page = await context.newPage();
				page.on("pageerror", (error) => errors.push(`${file}: ${error.message}`));
				const sep = path.includes("?") ? "&" : "?";
				const url = `${base}/${path}${sep}lang=${lang}&device=${width}&r=${Date.now()}`;
				for (let attempt = 0; ; attempt++) {
					await page.goto(url);
					try {
						await page.waitForSelector(path.startsWith("home") ? ".home__body" : ".wf-stage", { timeout: 20_000, state: "attached" });
						break;
					} catch (error) {
						if (attempt >= 5) throw error;
					}
				}
				if (path.startsWith("home")) {
					// The home page is not this mockup's: give it the same device.
					await page.addStyleTag({ path: join(repo, "mobile/qa/device.css") });
					await page.evaluate(({ top, bottom }) => {
						const root = document.documentElement;
						root.style.setProperty("--qa-safe-top", `${top}px`);
						root.style.setProperty("--qa-safe-bottom", `${bottom}px`);
						const bar = document.createElement("div");
						bar.className = top > 24 ? "qa-status" : "qa-status qa-status--small";
						bar.innerHTML = '<span class="qa-status__time">9:41</span><span class="qa-status__icons"><svg width="18" height="12" viewBox="0 0 18 12"><rect x="0" y="8" width="3" height="4" rx="1"/><rect x="5" y="5.5" width="3" height="6.5" rx="1"/><rect x="10" y="3" width="3" height="9" rx="1"/><rect x="15" y="0" width="3" height="12" rx="1"/></svg><svg width="26" height="12" viewBox="0 0 26 12"><rect x="0.5" y="0.5" width="22" height="11" rx="3.5" fill="none" stroke="currentColor" opacity="0.4"/><rect x="2" y="2" width="16" height="8" rx="2"/><rect x="24" y="4" width="1.5" height="4" rx="0.75" opacity="0.4"/></svg></span>';
						document.body.append(bar);
						if (bottom > 0) {
							const home = document.createElement("div");
							home.className = "qa-home";
							document.body.append(home);
						}
					}, d);
				}
				if (click) {
					await page.click(click);
					await page.waitForSelector(".home-menu");
				}
				await page.waitForTimeout(1500);
				await page.screenshot({ path: join(out, file) });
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
if (errors.length) console.log(`page errors:\n${errors.join("\n")}`);
