// The one list of backend operations the app's windows send. The type of the
// requester keeps the screens to it, and the desktop refuses any other name.
import { readdirSync, readFileSync } from "node:fs";
import { join, sep } from "node:path";
import { describe, expect, it } from "vitest";
import backendIdentity from "../../../cli/lib/control-plane-build-identity.json";
import operations from "@/contracts/windowBackendOperations.json";

const sources = readdirSync("src", { withFileTypes: true, recursive: true })
	.filter((entry) => entry.isFile() && /(?<!\.test)\.tsx?$/.test(entry.name))
	.map((entry) => join(entry.parentPath, entry.name).split(sep).join("/"))
	.filter((file) => !file.startsWith("src/test/"))
	.map((file) => ({ file, text: readFileSync(file, "utf8") }));
const screens = sources.filter(({ file }) => !file.startsWith("src/qa/"));

describe("the backend operations windows send", () => {
	it("go through the one requester that keeps to the list", () => {
		const senders = screens.filter(({ text }) =>
			text.includes('"dure_backend_request"'),
		);
		expect(senders.map(({ file }) => file)).toEqual([
			"src/lib/ipc/dureBackend.ts",
		]);
		// A cast would let a name past the compiler that the desktop then refuses.
		const casts = sources.filter(({ text }) =>
			/\bas DureBackendOperation\b/.test(text),
		);
		expect(casts.map(({ file }) => file)).toEqual([]);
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
});
