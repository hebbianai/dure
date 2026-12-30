// What the app's windows send to the Dure backend. The requester's type keeps
// screens to the list, and the desktop refuses any other name.
import { readdirSync, readFileSync } from "node:fs";
import { join, sep } from "node:path";
import { describe, expect, it } from "vitest";
import backendIdentity from "../../../cli/lib/control-plane-build-identity.json";
import operations from "../../../src-tauri/src/dure_backend_transport/operations.json";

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

	it.each(["get", "set"])("admits follow_checks.%s on screen routes", (verb) => {
		expect(operations.screens).toHaveProperty(
			[`agent_runtime.follow_checks.${verb}`],
			"agent_runtime.follow_checks.v1",
		);
	});

	it("are each sent by a screen", () => {
		const unsent = Object.keys({
			...operations.screens,
			...operations.local,
		}).filter(
			(operation) =>
				!screens.some(({ text }) => text.includes(`"${operation}"`)),
		);
		expect(unsent).toEqual([]);
	});

	// A backend over SSH isn't checked for what these need (#1751), so only a
	// requester bound to this computer's backend may send them.
	it("send what is listed for this computer's backend alone only there", () => {
		const local = Object.keys(operations.local);
		expect(local.length).toBeGreaterThan(0);
		for (const operation of local) {
			const senders = screens.filter(({ text }) =>
				text.includes(`"${operation}"`),
			);
			expect(senders.length, operation).toBeGreaterThan(0);
			for (const { file, text } of senders) {
				const bound = [
					...text.matchAll(
						/createDureBackendRequester\(\{\s*profileId:\s*([^,\s]+)/g,
					),
				].map((found) => found[1]);
				expect(bound.length, `${file}: ${operation}`).toBeGreaterThan(0);
				expect(new Set(bound), `${file}: ${operation}`).toEqual(
					new Set(['"local"']),
				);
			}
		}
	});

	it("each need a capability the backend has", () => {
		const { capabilities, platformCapabilities } = backendIdentity.identity;
		const declared = new Set<string>(capabilities);
		const macosOnly = [
			operations.local["agent_runtime.pr_review.person_answer.v1"],
			operations.local["macos_local_network.status"],
			operations.local["macos_local_network.request"],
		];
		const uniqueMacosOnly = [...new Set(macosOnly)].sort();
		for (const capability of uniqueMacosOnly) {
			expect(
				Object.entries(platformCapabilities)
					.filter(([, names]) => names.includes(capability))
					.map(([platform]) => platform)
					.sort(),
				capability,
			).toEqual(["macos"]);
		}
		const asked = Object.values(operations).flatMap((listed) =>
			Object.values(listed),
		);
		expect(
			[...new Set(asked.filter((capability) => !declared.has(capability)))].sort(),
		).toEqual(uniqueMacosOnly);
	});

	it("are refused by the desktop under the codes the screens know", () => {
		for (const name of [
			"backend_transport_operation_not_listed",
			"backend_transport_operation_local_only",
			"backend_transport_operation_full_window_only",
		]) {
			const code = `"${name}"`;
			expect(readFileSync(`${TRANSPORT}.rs`, "utf8")).toContain(code);
			expect(readFileSync("src/lib/ipc/dureBackend.ts", "utf8")).toContain(
				code,
			);
		}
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
