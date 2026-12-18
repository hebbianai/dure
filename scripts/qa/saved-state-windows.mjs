#!/usr/bin/env node
// Several windows changing the app's saved state at once, in WebKit: none may
// lose another's change (#2561). Each page runs in a web process of its own, as
// the app's windows do, with the app's storage code and a state of a real
// size. The write numbers come from this process, as they do from the app's.
//
// First the same windows take turns without the numbers. They must lose
// changes there, or this run could not have seen the fault.
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { webkit } from "@playwright/test";
import { createServer } from "vite";

const root = fileURLToPath(new URL("../../", import.meta.url));
const WINDOWS = 3;
const CHANGES = 120;
const STATE_KB = 400;

const page = `
import { DurableWriteCoordinator, durableWriteCoordinator } from "@/lib/persistence/durableWriteCoordinator";
import { createReferenceAwareLocalStorage } from "@/lib/persistence/persistStorage";
window.change = async (store, count, numbered) => {
	const storage = createReferenceAwareLocalStorage({
		coordinator: numbered ? durableWriteCoordinator : new DurableWriteCoordinator(),
	});
	for (let turn = 0; turn < count; turn += 1) {
		await storage.transact(store, (current) => ({
			value: { version: 1, state: { changes: (current?.state.changes ?? 0) + 1, rest: "x".repeat(${STATE_KB * 1024}) } },
			result: undefined,
		}));
		await new Promise((resolve) => setTimeout(resolve, Math.random() * 4));
	}
};
window.changes = (store) => createReferenceAwareLocalStorage().read(store, (current) => current?.state.changes ?? 0);
window.ready = true;
`;

const server = await createServer({
	root,
	configFile: false,
	logLevel: "error",
	server: { host: "127.0.0.1", port: 0 },
	resolve: { alias: { "@": `${root}src` } },
	plugins: [
		{
			name: "saved-state-windows",
			resolveId: (id) =>
				id === "/__saved_state.ts" ? `${root}src/__saved_state.ts` : undefined,
			load: (id) => (id === `${root}src/__saved_state.ts` ? page : undefined),
			configureServer(vite) {
				vite.middlewares.use((request, response, next) => {
					if (request.url !== "/__saved_state") return next();
					response.setHeader("Content-Type", "text/html");
					response.end(
						'<link rel="icon" href="data:,"><script type="module" src="/__saved_state.ts"></script>',
					);
				});
			},
		},
	],
});

// What src-tauri/src/durable_writes.rs answers.
const newest = new Map();
let unseen = 0;
const commands = {
	durable_write_take: ({ store, shown }) => raise(store, shown, 1),
	durable_write_newest: ({ store, shown }) => raise(store, shown, 0),
	durable_write_unseen: () => ++unseen,
};
function raise(store, shown, by) {
	newest.set(store, Math.max(newest.get(store) ?? 0, shown) + by);
	return newest.get(store);
}

let browser;
try {
	await server.listen();
	browser = await webkit.launch();
	const context = await browser.newContext();
	await context.exposeFunction("answerTheApp", (command, args) => {
		assert.ok(command in commands, `unexpected command ${command}`);
		return commands[command](args);
	});
	await context.addInitScript(() => {
		window.__TAURI_INTERNALS__ = {
			invoke: (command, args) => window.answerTheApp(command, args),
		};
	});
	const url = new URL("/__saved_state", server.resolvedUrls.local[0]).href;
	const open = async () => {
		const window = await context.newPage();
		await window.goto(url);
		await window.waitForFunction(() => window.ready);
		return window;
	};
	const windows = [];
	for (let index = 0; index < WINDOWS; index += 1) windows.push(await open());

	const race = async (store, numbered) => {
		await Promise.all(
			windows.map((window) =>
				window.evaluate(
					([name, count, withNumbers]) =>
						globalThis.change(name, count, withNumbers),
					[store, CHANGES, numbered],
				),
			),
		);
		return (await open()).evaluate((name) => globalThis.changes(name), store);
	};
	const expected = WINDOWS * CHANGES;
	const alone = await race("by-lock-alone", false);
	console.log(`The lock alone kept ${alone} of ${expected} changes.`);
	assert.ok(
		alone < expected,
		"The lock alone lost nothing here, so this run proves nothing. Run it again.",
	);
	const kept = await race("with-numbers", true);
	console.log(`With the write numbers: ${kept} of ${expected}.`);
	assert.equal(kept, expected);
	assert.equal(unseen, 0, "a window went ahead without seeing the newest write");
	console.log("PASS: no window lost another's change");
} finally {
	await browser?.close();
	await server.close();
}
