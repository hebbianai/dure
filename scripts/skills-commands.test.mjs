// Guards the shipped agent skills against CLI drift. A skill that names a
// command the CLI no longer dispatches is worse than no skill at all: the
// agent reading it will run the command and get "Unknown command". So every
// `dure <group>` written as a command inside cli/skills/**/SKILL.md must
// still resolve in cli/dure.mjs's own dispatch, and the dispatch list is
// read out of that source rather than restated here — a hardcoded copy
// would drift in exactly the way this test exists to prevent.
//
// Dispatching is not the same as working, so a second check rejects groups the
// CLI still answers but no longer performs — see `retiredCommands`. What
// remains unguarded is everything below group level: a subcommand, a flag, or
// an option's shape.
//
// It also holds `dure skills list` to the truth: an agent discovers skills
// through that listing, so a shipped skill that the listing omits is
// invisible no matter how good it is.
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import { BACKEND_MODULE_COMMAND_NAMES } from "../cli/lib/backend-module-commands.mjs";
import { readBundledGuide } from "../cli/lib/skills-get-command.mjs";
import { scriptTestEnvironment } from "./lib/script-test-environment.mjs";

const repoRoot = fileURLToPath(new URL("..", import.meta.url));
const cliPath = join(repoRoot, "cli", "dure.mjs");
const skillsRoot = join(repoRoot, "cli", "skills");

const cleanups = [];
afterEach(() => {
	for (const cleanup of cleanups.splice(0).reverse()) cleanup();
});

/** The CLI's real top-level command groups, derived from its dispatch: the
 *  `cmd === "x"` guards. */
function dispatchedCommands(source) {
	const names = new Set(BACKEND_MODULE_COMMAND_NAMES);
	for (const match of source.matchAll(/\bcmd === "([^"]+)"/g)) names.add(match[1]);
	return names;
}

/** The literal shape a retirement branch must use for the scan below to see
 *  it: the command named the way an agent types it. Interpolating the name
 *  (`dure ${cmd} has been retired`) does not match, and neither does a
 *  rephrasing — see RETIREMENT_PHRASING_ASSUMPTION. */
const RETIREMENT_MESSAGE = /\bdure ([a-z][a-z0-9-]*) has been retired\b/g;

/** Retirements that end a subsystem rather than a command group, so the scan
 *  must not expect a command name in them. Matched against the text around the
 *  word "retired", with hyphens normalized, so one entry covers "file mailbox"
 *  and "file-mailbox". Keep this short: every addition is a message the command
 *  scan cannot read, and the point of the list is to stay auditable. */
const SUBSYSTEM_RETIREMENTS = ["legacy session daemon", "file mailbox", "legacy terminal runtime"];

/** Groups the dispatch still answers but no longer performs. Resolving is not
 *  the same as working: `dure checkpoint` is retired inside the dispatch, so it
 *  exits 0, writes one stderr line and does nothing — invisible to the check
 *  above, which is exactly how a retired command survived in a shipped skill.
 *
 *  ASSUMPTION (RETIREMENT_PHRASING_ASSUMPTION): every future top-level
 *  retirement writes RETIREMENT_MESSAGE's exact wording with the name spelled
 *  out. Nothing in the CLI enforces that. A branch that says "dure foo is no
 *  longer available", or builds the same sentence by interpolation, is perfectly
 *  good output that this scan cannot read — and it degrades *silently*, because
 *  the floor below stays satisfied by whichever retirements still match.
 *  `unreadableRetirements` exists to convert that one direction into a loud
 *  failure. The opposite drift is already loud: move a retirement branch out of
 *  the top-level `if` chain and the alias walk-back reaches past it into a
 *  working command's guard, which the floor rejects. */
function retiredCommands(source) {
	const retired = new Set();
	for (const match of source.matchAll(RETIREMENT_MESSAGE)) {
		retired.add(match[1]);
		const guard = source.lastIndexOf("\n  if (", match.index);
		if (guard < 0) continue;
		for (const alias of source.slice(guard, match.index).matchAll(/\bcmd === "([^"]+)"/g)) {
			retired.add(alias[1]);
		}
	}
	return retired;
}

/** Every mention of retirement in the CLI's output that `retiredCommands`
 *  cannot account for. Comment lines are dropped first — they explain
 *  retirements rather than announcing them — and each surviving mention must
 *  either carry a command name in the expected form or sit next to a known
 *  subsystem retirement. Anything else is a retirement this file has stopped
 *  covering, and the test says so instead of quietly shrinking.
 *
 *  This narrows the silent window; it does not close it. An interpolated name
 *  or a reworded sentence is caught, because both still say "retired". A
 *  retirement that avoids the word altogether — "dure foo is no longer
 *  available" — is invisible to this and to `retiredCommands` alike, and no
 *  cheap textual check finds it. That residue is the honest cost of reading
 *  intent out of message text instead of out of a declared registry. */
function unreadableRetirements(source) {
	const emitted = source
		.split("\n")
		.filter((line) => !/^\s*(\/\/|\*|\/\*)/.test(line))
		.join("\n");
	const unreadable = [];
	for (const match of emitted.matchAll(/retired/gi)) {
		const window = emitted
			.slice(Math.max(0, match.index - 160), match.index + 160)
			.replaceAll("-", " ");
		if (new RegExp(RETIREMENT_MESSAGE.source).test(window)) continue;
		if (SUBSYSTEM_RETIREMENTS.some((known) => window.includes(known))) continue;
		unreadable.push(window.trim());
	}
	return unreadable;
}

/** Only text written as code counts as a command. Fenced blocks and inline
 *  spans are where a skill tells an agent what to run; surrounding prose may
 *  say "dure" as an ordinary word and must never be parsed as an invocation. */
function codeSpans(markdown) {
	const spans = [];
	const prose = markdown.replace(/```[^\n]*\n([\s\S]*?)```/g, (_match, body) => {
		spans.push(body);
		return "\n";
	});
	for (const match of prose.matchAll(/`([^`\n]+)`/g)) spans.push(match[1]);
	return spans;
}

/** Every top-level group a skill invokes, e.g. "run" from `dure run "..."`.
 *  What `skills get` is given names a guide and a page, not a command. */
function invokedCommands(markdown) {
	const invoked = new Set();
	for (const span of codeSpans(markdown)) {
		const commands = span.replace(/\bdure\s+skills\s+get(?:\s+[a-z][a-z0-9-]*){1,2}/g, "dure skills");
		for (const match of commands.matchAll(/(?:^|[\s(;&|])dure\s+([a-z][a-z0-9-]*)/g)) {
			invoked.add(match[1]);
		}
	}
	return invoked;
}

function shippedSkills() {
	return readdirSync(skillsRoot, { withFileTypes: true })
		.filter((entry) => entry.isDirectory() && existsSync(join(skillsRoot, entry.name, "SKILL.md")))
		.map((entry) => entry.name)
		.sort();
}

function readSkill(name) {
	return readFileSync(join(skillsRoot, name, "SKILL.md"), "utf8");
}

/** The topic pages of a skill: what `dure skills get NAME TOPIC` serves. */
function topicNames(name) {
	const folder = join(skillsRoot, name, "topics");
	if (!existsSync(folder)) return [];
	return readdirSync(folder).filter((file) => file.endsWith(".md")).map((file) => file.slice(0, -3)).sort();
}

function readTopic(name, topic) {
	return readFileSync(join(skillsRoot, name, "topics", `${topic}.md`), "utf8");
}

function readGuidance(name) {
	const guide = join(skillsRoot, name, "GUIDE.md");
	return readSkill(name) + (existsSync(guide) ? readFileSync(guide, "utf8") : "")
		+ topicNames(name).map((topic) => readTopic(name, topic)).join("");
}

function runCli(args, options = {}) {
	return execFileSync(process.execPath, [cliPath, ...args], {
		encoding: "utf8",
		...options,
	});
}

/** A disposable working folder that is also HOME, and no Dure settings of the
 *  caller: what a command under test writes, it writes there. */
function isolated() {
	const root = mkdtempSync(join(tmpdir(), "dure-skill-guide-"));
	cleanups.push(() => rmSync(root, { recursive: true, force: true }));
	return { cwd: root, env: scriptTestEnvironment({ HOME: root, DURE_HOME: join(root, "dure-home"), HMUX_DISCOVERY_ROOT: join(root, "discovery"), DURE_APP_CHANNEL: "stable" }) };
}

const cliSource = readFileSync(cliPath, "utf8");
const commands = dispatchedCommands(cliSource);
const retired = retiredCommands(cliSource);
const skills = shippedSkills();

describe("dure CLI dispatch extraction", () => {
	it("finds the command groups the CLI actually handles", () => {
		// A sanity floor on the extraction itself: if this regressed to an
		// empty or tiny set, every drift assertion below would pass vacuously.
		expect(commands.size).toBeGreaterThan(30);
		for (const known of ["run", "ls", "read", "send", "wait", "feedback", "computer", "skills"]) {
			expect(commands).toContain(known);
		}
		expect(commands).not.toContain("definitely-not-a-dure-command");
	});

	it("finds retired groups without sweeping up working ones", () => {
		// Same floor, for the retirement scan: it must find something, every
		// name it finds must be a real dispatched group, and it must never
		// reach a command that still does its job.
		expect(retired.size).toBeGreaterThan(0);
		for (const group of retired) expect(commands).toContain(group);
		for (const working of ["run", "ls", "read", "send", "wait", "feedback"]) {
			expect(retired).not.toContain(working);
		}
	});

	it("leaves no retirement message the scan cannot account for", () => {
		// The scan reads one phrasing. Without this, a retirement worded any
		// other way would go uncovered and nothing would say so. If this fails
		// on a legitimate new message, either give it RETIREMENT_MESSAGE's
		// wording or add its subsystem to SUBSYSTEM_RETIREMENTS — do not widen
		// the scan's regex until it matches prose.
		expect(unreadableRetirements(cliSource)).toEqual([]);
	});

	it("catches the retirement wordings it claims to, and admits the one it misses", () => {
		// Interpolating the name, or rewording around it, is good human output
		// that `retiredCommands` cannot read. These are the cases the check
		// converts from silent to loud.
		expect(unreadableRetirements("fail(`dure ${cmd} has been retired`);")).toHaveLength(1);
		expect(unreadableRetirements('fail("dure foo was retired in 2026");')).toHaveLength(1);
		expect(unreadableRetirements('fail("dure foo has been retired");')).toEqual([]);
		// And the limit, pinned so nobody reads this as a closed door: drop the
		// word "retired" and both scans go blind.
		expect(unreadableRetirements('fail("dure foo is no longer available");')).toEqual([]);
	});
});

describe("shipped skills only name commands the CLI dispatches", () => {
	it("ships at least one skill to check", () => {
		expect(skills.length).toBeGreaterThan(0);
	});

	for (const name of skills) {
		it(`${name} names only real command groups`, () => {
			const invoked = [...invokedCommands(readGuidance(name))].sort();
			expect(invoked.length).toBeGreaterThan(0);
			expect(invoked.filter((group) => !commands.has(group))).toEqual([]);
		});

		it(`${name} tells no agent to run a retired command`, () => {
			// Write a retired command as prose (`auto`, not `dure auto`) when a
			// skill needs to warn that it is gone; a `dure …` span reads as an
			// instruction to run it, to this check and to an agent alike.
			const invoked = [...invokedCommands(readGuidance(name))].sort();
			expect(invoked.filter((group) => retired.has(group))).toEqual([]);
		});

		it(`${name} declares frontmatter matching its directory`, () => {
			const markdown = readSkill(name);
			expect(markdown.startsWith("---\n")).toBe(true);
			const frontmatter = markdown.slice(4, markdown.indexOf("\n---\n", 3));
			expect(frontmatter).toMatch(new RegExp(`^name:\\s*${name}\\s*$`, "m"));
			expect(frontmatter).toMatch(/^description:/m);
		});
	}
});

/** Runs `skills list` once, lazily. Spawning it in a describe body instead
 *  would turn a non-zero exit into a collection error that takes every test
 *  in this file down with it, reporting "no tests" rather than one failure. */
let listingOnce;
function skillsListing() {
	listingOnce ??= runCli(["skills", "list"]);
	return listingOnce;
}

describe("dure skills list", () => {
	it("names every skill directory bundled under cli/skills", () => {
		const listed = new Set(skillsListing().split("\n").map((line) => line.trim()));
		for (const name of skills) expect(listed).toContain(name);
	});

	it("names the separately shipped orchestration skill and how to install it", () => {
		// dure-orchestration ships from orchestration/integration/SKILL.md, not
		// from cli/skills, so reading the bundle directory alone under-reports
		// what an agent has. The listing must say so rather than stay silent.
		const listing = skillsListing();
		const listed = new Set(listing.split("\n").map((line) => line.trim()));
		expect(listed).toContain("dure-orchestration");
		expect(listing).toContain("dure integration install");
	});
});

describe("dure skills path", () => {
	it("prints the folder that holds the bundled skills", () => {
		expect(runCli(["skills", "path"], isolated())).toBe(`${skillsRoot}\n`);
	});
});

describe("dure skills install", () => {
	it("installs each bundled skill into the working directory", () => {
		const scratch = mkdtempSync(join(tmpdir(), "dure-skills-install-"));
		cleanups.push(() => rmSync(scratch, { recursive: true, force: true }));
		for (const name of skills) {
			runCli(["skills", "install", name], { cwd: scratch });
			const installed = join(scratch, ".claude", "skills", name, "SKILL.md");
			expect(existsSync(installed)).toBe(true);
			expect(readFileSync(installed, "utf8")).toBe(readSkill(name));
		}
	});
});

describe("dure skills get", () => {
	it.each(["dure", "dure-browser"])("reads %s from the selected CLI, not the provider or working directory", (name) => {
		const options = isolated();
		for (const directory of [join(options.cwd, ".codex", "skills", name), join(options.cwd, "cli", "skills", name)]) {
			mkdirSync(directory, { recursive: true });
			writeFileSync(join(directory, "GUIDE.md"), "wrong installation");
			writeFileSync(join(directory, "SKILL.md"), "stale provider instructions");
		}
		const expected = readFileSync(join(skillsRoot, name, "GUIDE.md"), "utf8");
		expect(runCli(["skills", "get", name], options)).toBe(expected);
		const result = JSON.parse(runCli(["skills", "get", name, "--json"], options));
		expect(result).toMatchObject({ schemaVersion: 1, name, markdown: expected });
		const version = JSON.parse(runCli(["version", "--json"], options));
		expect(result.cli).toEqual({ packageVersion: version.packageVersion, buildId: version.buildId });
		expect(existsSync(options.env.DURE_HOME)).toBe(false);
		expect(existsSync(options.env.HMUX_DISCOVERY_ROOT)).toBe(false);
	});

	it("serves the full bundled skill when it has no separate guide", () => {
		expect(runCli(["skills", "get", "dure-cli"], isolated())).toBe(readSkill("dure-cli"));
	});

	it.each([[], ["missing"], ["../dure"], ["dure", "extra"], ["dure", "../GUIDE"], ["dure", "run", "more"], ["dure", "--reference", "other.md"], ["dure", "--global"]].map((args) => ({ args })))("refuses an unsupported guide request $args", ({ args }) => {
		expect(() => runCli(["skills", "get", ...args], { ...isolated(), stdio: "pipe" })).toThrow();
	});

	it("prints one topic of a guide, from the selected CLI", () => {
		const options = isolated();
		const topic = topicNames("dure").at(-1);
		expect(runCli(["skills", "get", "dure", topic], options)).toBe(readTopic("dure", topic));
		const result = JSON.parse(runCli(["skills", "get", "dure", topic, "--json"], options));
		expect(result).toMatchObject({ schemaVersion: 1, name: "dure", topic, markdown: readTopic("dure", topic) });
		expect(existsSync(options.env.DURE_HOME)).toBe(false);
	});

	it("reads every topic page of the bundle, and only pages a request can name", () => {
		const usage = "Usage: dure skills get <name> [topic] [--json]";
		for (const topic of topicNames("dure")) {
			expect(readBundledGuide({ src: skillsRoot, args: ["get", "dure", topic], usage })).toEqual({ name: "dure", topic, markdown: readTopic("dure", topic) });
		}
		const bundle = mkdtempSync(join(tmpdir(), "dure-skill-bundle-"));
		cleanups.push(() => rmSync(bundle, { recursive: true, force: true }));
		mkdirSync(join(bundle, "notes", "topics"), { recursive: true });
		writeFileSync(join(bundle, "notes", "SKILL.md"), "the notes skill");
		for (const file of ["plan.md", "README.md", "my_topic.md", "draft.txt"]) writeFileSync(join(bundle, "notes", "topics", file), file);
		expect(readBundledGuide({ src: bundle, args: ["get", "notes"], usage })).toEqual({ name: "notes", topic: undefined, markdown: "the notes skill" });
		expect(readBundledGuide({ src: bundle, args: ["get", "notes", "plan"], usage })).toEqual({ name: "notes", topic: "plan", markdown: "plan.md" });
		expect(readBundledGuide({ src: bundle, args: ["get", "notes", "draft"], usage })).toEqual({ error: "The 'notes' guide has no topic 'draft'. Its topics: plan" });
		for (const topic of ["README", "my_topic", "plan.md", "../SKILL"]) {
			expect(readBundledGuide({ src: bundle, args: ["get", "notes", topic], usage })).toEqual({ error: usage });
		}
	});

	it("answers an unknown topic with the topics there are", () => {
		const failure = (args) => {
			try {
				runCli(["skills", "get", ...args], { ...isolated(), stdio: "pipe" });
			} catch (error) {
				return { status: error.status, stdout: error.stdout, stderr: error.stderr };
			}
			throw new Error(`dure skills get ${args.join(" ")} was not refused`);
		};
		expect(failure(["dure", "extra"])).toEqual({
			status: 2,
			stdout: "",
			stderr: `The 'dure' guide has no topic 'extra'. Its topics: ${topicNames("dure").join(", ")}\n`,
		});
		expect(topicNames("dure-cli")).toEqual([]);
		expect(failure(["dure-cli", "run"])).toEqual({
			status: 2,
			stdout: "",
			stderr: "The 'dure-cli' guide has no topics. Read it with: dure skills get dure-cli\n",
		});
	});
});

// The page every agent reads stays one page (#4903). What needs more room goes
// to the command's --help or to a topic page, which only the agent that needs
// it reads.
describe("the dure guide", () => {
	const guide = readFileSync(join(skillsRoot, "dure", "GUIDE.md"), "utf8");

	it("is the page the personal reply instructions point to", () => {
		const replies = readFileSync(join(repoRoot, "crates/dure-app/control-plane/src/phone_hub/personal_replies.rs"), "utf8");
		expect(replies).toContain("cli/skills/dure/GUIDE.md");
		expect(guide).toContain("file: sales-by-month.png");
	});

	it("is at most 12,000 characters, and its installed stub 2,500", () => {
		expect(guide.length).toBeLessThanOrEqual(12_000);
		expect(readSkill("dure").length).toBeLessThanOrEqual(2_500);
	});

	it("keeps the lead guide within 20,000 characters", () => {
		expect(readSkill("dure-lead").length).toBeLessThanOrEqual(20_000);
	});

	it.each(["send", "run"])("keeps dure %s --help within 7,000 characters", (command) => {
		expect(runCli([command, "--help"], isolated()).length).toBeLessThanOrEqual(7_000);
	});

	it.each(["send", "run", "schedule", "notify"])("links only to available topics in dure %s --help", (command) => {
		const help = runCli([command, "--help"], isolated());
		const topics = [...help.matchAll(/dure skills get dure ([\w-]+)/g)].map((match) => match[1]);
		expect(topics.length).toBeGreaterThan(0);
		for (const topic of topics) expect(topicNames("dure")).toContain(topic);
	});

	// A topic page is read whole by the agent that needs it, so it stays a page
	// too. What doesn't fit there is said by the command: in its --help, or
	// where it refuses.
	it("has topic pages of at most 6,000 characters, as every skill", () => {
		const pages = skills.flatMap((name) => topicNames(name).map((topic) => [`${name} ${topic}`, readTopic(name, topic).length]));
		expect(pages.length).toBeGreaterThan(0);
		expect(pages.filter(([, length]) => length > 6_000)).toEqual([]);
	});

	it("names every topic page, and no page that isn't there", () => {
		const named = new Set();
		for (const match of guide.matchAll(/→ ([a-z][a-z, -]*)/g)) {
			for (const topic of match[1].split(",")) named.add(topic.trim());
		}
		expect([...named].sort()).toEqual(topicNames("dure"));
	});

	it("is pointed to, from the skills and the CLI's own text, only by pages that are there", () => {
		const libRoot = join(repoRoot, "cli", "lib");
		const texts = [
			...skills.map((name) => readGuidance(name)),
			cliSource,
			...readdirSync(libRoot).filter((file) => file.endsWith(".mjs")).map((file) => readFileSync(join(libRoot, file), "utf8")),
		];
		const pointers = new Set();
		for (const text of texts) {
			for (const match of text.matchAll(/dure skills get ([a-z][a-z0-9-]*) ([a-z][a-z0-9-]*)(?=['`"])/g)) {
				pointers.add(`${match[1]} ${match[2]}`);
			}
		}
		expect(pointers.size).toBeGreaterThan(0);
		expect([...pointers].filter((pointer) => {
			const [name, topic] = pointer.split(" ");
			return !topicNames(name).includes(topic);
		})).toEqual([]);
	});
});

// The table's own text, so a note filed under the wrong subcommand shows.
describe("dure skills help", () => {
	const NOTES = {
		get: "also when an installed copy is older",
		states: "outdated",
		separate: "dure-orchestration is shipped separately",
		folder: "Without --global, install copies one skill",
		providers: "then install creates the folder",
		first: "It doesn't install a skill for the first time",
		removes: "edited or not",
	};

	it.each([
		{ name: "get", has: ["get"] },
		{ name: "list", has: ["separate"] },
		{ name: "path", has: [] },
		{ name: "status", has: ["states", "separate"] },
		{ name: "install", has: ["folder", "providers"] },
		{ name: "update", has: ["states", "first"] },
		{ name: "remove", has: ["removes"] },
	])("$name --help holds only the notes about it: $has", ({ name, has }) => {
		const [, ...paragraphs] = runCli(["skills", name, "--help"], isolated()).trim().split("\n\n");
		const notes = paragraphs.join("\n\n");
		for (const [key, text] of Object.entries(NOTES)) {
			if (has.includes(key)) expect(notes).toContain(text);
			else expect(notes).not.toContain(text);
		}
		expect(paragraphs).toHaveLength(has.length);
	});
});
