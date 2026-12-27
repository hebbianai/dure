import { readdirSync, readFileSync } from "node:fs";
import { beforeEach, describe, expect, it } from "vitest";
import { setLang, t } from "@/lib/i18n";
import {
	PANE_HEALTH_REASON_WORDS,
	paneHealthReasonWords,
} from "@/lib/workspace/pane/paneHealthReason";

const read = (path: string) => readFileSync(path, "utf8");
const codes = (text: string, code: RegExp) =>
	[...text.matchAll(code)].map(([, found]) => found);

/** The Rust sources of a folder, without the files that hold only tests. */
const rust = (folder: string): string =>
	readdirSync(folder, { recursive: true, encoding: "utf8" })
		.filter((file) => file.endsWith(".rs") && !/tests?\.rs$/.test(file))
		.map((file) => read(`${folder}/${file}`))
		.join("\n");
/** The body of the block that starts at `start`. */
const block = (text: string, start: string, end: string) => {
	const from = text.indexOf(start);
	expect(from, `"${start}" is gone: read the codes where they are now`).toBeGreaterThan(-1);
	return text.slice(from, text.indexOf(end, from));
};
const snake = (name: string) =>
	name.replace(/(?!^)([A-Z])/g, "_$1").toLowerCase();

const REMOTE = /"(remote_hmux_[a-z_]+)[":]/g;

/** Where the reasons a pane can carry are made, and the codes written there. */
const SOURCES: Record<string, () => string[]> = {
	"a recovery of the pane's session": () =>
		[
			"src/lib/sessions/managed/automaticManagedShellService.ts",
			"src/lib/sessions/managed/automaticManagedRebootRecoveryService.ts",
			"src/lib/sessions/launch/managedAgentFirstStart.ts",
		].flatMap((path) =>
			codes(
				read(path),
				/(?:fail\(\s*|^\t\t+)"((?:automatic|first|worktree)_[a-z_]+)"/gm,
			),
		),
	"the attachment in the window": () =>
		[
			"src/lib/terminal/structuredTerminalRecordAdapter.ts",
			"src/lib/hmux/failure/structuredTerminalAttachFailure.ts",
			"src/components/terminal/structured/useStructuredTerminalViewportTransport.ts",
		].flatMap((path) => codes(read(path), /"(structured_terminal_[a-z_]+)"/g)),
	"the session on a server": () =>
		[
			"src/lib/hmux/remote/remoteHmuxBroker.ts",
			"src/lib/hmux/remote/remoteHmuxAttachGeneration.ts",
			"src/lib/hmux/failure/structuredTerminalAttachFailure.ts",
		].flatMap((path) => codes(read(path), REMOTE)),
	"the SSH target": () => codes(rust("src-tauri/src/ssh"), REMOTE),
	"the attachment in the app": () =>
		codes(
			rust("src-tauri/src/hmux"),
			/"(?:\{error\}; )?(hmux_(?:structured|adapter)_[a-z_]+)[":]/g,
		),
	"the attachment on Windows": () =>
		codes(read("src-tauri/src/windows_hmux.rs"), /"(hmux_(?:structured|windows_runtime|catalog)_[a-z_]+)[":]/g),
	"a refusal by the Host": () =>
		codes(
			block(read("hmux/crates/hmux-client/src/error.rs"), "pub enum HostErrorCode {", "}"),
			/^\s+([A-Z]\w+),$/gm,
		).map(snake),
	"the SSH connection": () =>
		codes(
			read("hmux/crates/hmux-ssh-transport/src/error.rs"),
			/=> "(hmux_ssh_[a-z_]+)"/g,
		).filter(
			// Only a forwarded port and the list of ports give these; a pane's
			// attachment has neither.
			(code) => !/^hmux_ssh_(ports_unlisted|forward_)/.test(code),
		),
	"the list of a server's sessions": () =>
		codes(
			read("hmux/crates/hmux-ssh-transport/src/catalog.rs"),
			/=> "(hmux_[a-z_]+)"/g,
		),
};

beforeEach(() => setLang("en"));

describe("the words of a pane's health reasons", () => {
	it.each(Object.entries(SOURCES))(
		"has words for every code that comes from %s",
		(_source, find) => {
			const found = [...new Set(find())];
			expect(found.length).toBeGreaterThan(0);
			expect(found.filter((code) => !paneHealthReasonWords(code))).toEqual([]);
		},
	);

	it.each(Object.keys(PANE_HEALTH_REASON_WORDS))(
		"says %s in a sentence, bare and with what follows it",
		(code) => {
			const words = paneHealthReasonWords(code);
			expect(words).toBe(t(PANE_HEALTH_REASON_WORDS[code]));
			expect(words).toMatch(/^[A-Z].*[a-z.]$/);
			expect(words).not.toContain("_");
			expect(paneHealthReasonWords(`${code}: more about it`)).toBe(words);
			expect(paneHealthReasonWords(`Error: ${code}`)).toBe(words);
		},
	);

	it.each([
		["Hmux transport closed", "transport_closed"],
		["Hmux transport closed; input sent before the close may not have reached the session", "transport_closed"],
		["Hmux Host sent closed transport while client expected terminal_viewport_frame", "transport_closed"],
		["Hmux Host refused attach (SessionExited): session already exited", "session_exited"],
		["hmux_session_exited: session already exited", "session_exited"],
		['Hmux session "s1" was not found in workspace "w1"', "remote_hmux_session_not_found"],
		["Hmux Host selected an unsupported protocol version", "unsupported_protocol_version"],
	])("knows the sentence %s", (reason, code) => {
		expect(paneHealthReasonWords(reason)).toBe(t(PANE_HEALTH_REASON_WORDS[code]));
	});

	it.each([
		"",
		"a_reason_nobody_wrote_yet",
		"constructor",
		"structured terminal reconnect exhausted",
		"Hmux Host refused attach (SomethingNew): no",
	])("has none for %j", (reason) => {
		expect(paneHealthReasonWords(reason)).toBeUndefined();
	});
});
