// What the app's windows send to the Dure backend. The requester's type keeps
// screens to the list, and the desktop refuses any other name.
import { readdirSync, readFileSync } from "node:fs";
import { join, sep } from "node:path";
import { describe, expect, it } from "vitest";
import backendIdentity from "../../../cli/lib/control-plane-build-identity.json";
import operations from "../../../src-tauri/src/dure_backend_transport/window_operations.json";

const TRANSPORT = "src-tauri/src/dure_backend_transport";
const sources = readdirSync("src", { withFileTypes: true, recursive: true })
	.filter((entry) => entry.isFile() && /(?<!\.test)\.tsx?$/.test(entry.name))
	.map((entry) => join(entry.parentPath, entry.name).split(sep).join("/"))
	.filter((file) => !file.startsWith("src/test/"))
	.map((file) => ({ file, text: readFileSync(file, "utf8") }));
const screens = sources.filter(({ file }) => !file.startsWith("src/qa/"));
const naming = (files: typeof sources, text: RegExp) =>
	files.filter((source) => text.test(source.text)).map(({ file }) => file);

describe("the backend operations windows send", () => {
	it("go through the one requester that keeps to the list", () => {
		const requester = ["src/lib/ipc/dureBackend.ts"];
		expect(naming(screens, /["'`]dure_backend_request["'`]/)).toEqual(
			requester,
		);
		// A cast would let a name past the compiler that the desktop then refuses.
		expect(naming(sources, /\bas DureBackend(Qa)?Operation\b/)).toEqual([]);
		// A QA page's operation works in development and fails in a release.
		expect(naming(screens, /\bDureBackendQaOperation\b/)).toEqual(requester);
	});

	it("are each sent by a screen", () => {
		const unsent = Object.keys(operations.screens).filter(
			(operation) =>
				!screens.some(({ text }) => text.includes(`"${operation}"`)),
		);
		expect(unsent).toEqual([]);
	});

	it("each need a capability the backend has", () => {
		const declared = new Set<string>(backendIdentity.identity.capabilities);
		const asked = [
			...Object.values(operations.screens),
			...Object.values(operations.qa),
		];
		expect(asked.filter((capability) => !declared.has(capability))).toEqual([]);
	});

	it("are refused by the desktop under the code the screens know", () => {
		const code = '"backend_transport_operation_not_listed"';
		expect(readFileSync(`${TRANSPORT}.rs`, "utf8")).toContain(code);
		expect(readFileSync("src/lib/ipc/dureBackend.ts", "utf8")).toContain(code);
	});
});

/** A feed has a list of its own in the desktop (`subscription.rs`). */
it("the desktop knows every feed a screen subscribes to", () => {
	const feeds = new Set(
		screens.flatMap(({ text }) => text.match(/"[a-z_.]+\.subscribe"/g) ?? []),
	);
	expect(feeds.size).toBeGreaterThan(2);
	const known = readFileSync(`${TRANSPORT}/subscription.rs`, "utf8").split(
		"#[cfg(test)]",
	)[0];
	expect([...feeds].filter((feed) => !known.includes(feed))).toEqual([]);
});
