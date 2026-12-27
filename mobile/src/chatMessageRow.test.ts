import { afterEach, describe, expect, it, vi } from "vitest";
import vectors from "../../crates/dure-app/team/testdata/content-v1.json";
import { isAllowedLink } from "@/lib/team/messageContent";
import { messageRow } from "./chatMessageRow";
import { t } from "./i18n";
import { openExternal } from "./openExternal";
import {
	DEFAULT_SETTINGS_PREFERENCES,
	saveSettingsPreferences,
} from "./settingsPreferences";

vi.mock("./openExternal", () => ({ openExternal: vi.fn(async () => null) }));

const copyText = async () => true;
const row = (role: "user" | "agent", text: string, truncated = false) =>
	messageRow(role, text, truncated, copyText);
const phoneIn = (language: "en" | "ko") =>
	saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });

afterEach(() => localStorage.clear());

// line-breaking.css wraps a message's words by their own language where the
// phone's would wrap them wrong (#1521).
describe("messageRow", () => {
	it("gives Korean words their language on an English phone", () => {
		phoneIn("en");
		expect(
			row("user", "설정 화면을 고쳐 줘")
				.querySelector(".chat__p")
				?.getAttribute("lang"),
		).toBe("ko");
		expect(
			row("agent", "設定画面を直しました。").querySelector("[lang]"),
		).toBeNull();
	});

	it("gives Japanese and Chinese words theirs on a Korean phone", () => {
		phoneIn("ko");
		expect(
			row("agent", "設定画面を直しました。")
				.querySelector(".chat__p")
				?.getAttribute("lang"),
		).toBe("ja");
		expect(
			row("agent", "- 已修复设置页面。")
				.querySelector("ul")
				?.getAttribute("lang"),
		).toBe("zh");
		expect(
			row("user", "설정 화면을 고쳐 줘").querySelector("[lang]"),
		).toBeNull();
	});

	it("leaves the bubble's code and notes in the phone's language", () => {
		phoneIn("ko");
		const tagged = row(
			"agent",
			"設定画面を直しました。\n\n```\npnpm test\n```",
			true,
		);
		expect(tagged.querySelector(".chat__p")?.getAttribute("lang")).toBe("ja");
		expect(tagged.querySelector(".chat__bubble")?.hasAttribute("lang")).toBe(
			false,
		);
		expect(
			tagged.querySelector(".chat__code-block")?.closest("[lang]"),
		).toBeNull();
		expect(
			tagged.querySelector(".chat__truncated")?.closest("[lang]"),
		).toBeNull();
	});
});

/** What a message may draw: never a tag that runs, loads or navigates. */
const DRAWN = new Set([
	"DIV", "P", "BR", "SPAN", "STRONG", "EM", "DEL", "CODE", "PRE", "BUTTON", "BLOCKQUOTE", "UL", "OL", "LI",
	"H1", "H2", "H3", "H4", "H5", "H6", "HR", "TABLE", "THEAD", "TBODY", "TR", "TH", "TD", "svg", "path", "IMG",
]);

// The phone reads a message with the one parser the desktop does (#3014):
// its shared vectors, hostile ones among them, draw as text on the phone too.
describe("an agent's message on the phone", () => {
	it.each(vectors.cases.map((vector) => [vector.name, vector] as const))("draws %s as text only", (_name, vector) => {
		const drawn = row("agent", vector.body);
		for (const node of drawn.querySelectorAll("*")) {
			expect(DRAWN.has(node.tagName), node.tagName).toBe(true);
			for (const { name } of node.attributes) {
				expect(name.startsWith("on") || name === "href" || name === "src" && node.tagName !== "IMG", name).toBe(false);
			}
		}
		// A link opens only the web, through the system browser.
		vi.mocked(openExternal).mockClear();
		for (const link of drawn.querySelectorAll<HTMLButtonElement>(".chat__link")) link.click();
		for (const [url] of vi.mocked(openExternal).mock.calls) {
			expect(isAllowedLink(url)).toBe(true);
			expect(url).toMatch(/^https?:\/\//i);
		}
		// Only the copy buttons' own pictures are images.
		for (const image of drawn.querySelectorAll("img")) expect(image.closest(".chat__code-copy")).not.toBeNull();
	});

	it("draws headings, a list, a command to copy, a table that scrolls and a rule", () => {
		const fence = "```";
		const drawn = row(
			"agent",
			[
				"## Sign-in needed",
				"1. Open Terminal.",
				"2. Paste this:",
				"",
				`${fence}sh`,
				"gh auth login",
				fence,
				"",
				"| Step | State |",
				"| --- | ---: |",
				"| Sign | ~~done~~ |",
				"",
				"---",
			].join("\n"),
		);
		expect(drawn.querySelector("h2.chat__heading")?.textContent).toBe("Sign-in needed");
		expect([...drawn.querySelectorAll("ol > li")].map((item) => item.textContent)).toEqual(["Open Terminal.", "Paste this:"]);
		expect(drawn.querySelector(".chat__code-block code")?.textContent).toBe("gh auth login");
		expect(drawn.querySelector(".chat__code-copy")).not.toBeNull();
		const state = drawn.querySelector(".chat__table td:last-child") as HTMLElement;
		expect(state.style.textAlign).toBe("right");
		expect(state.querySelector(":scope > .chat__cell > del")?.textContent).toBe("done");
		expect(drawn.querySelector("hr.chat__rule")).not.toBeNull();
	});

	// The desktop opens a Markdown link to a file (#2908); the phone opens no
	// file on its author's computer, so the link is the text it was written as.
	it("shows a Markdown link to a file as it was written, with nothing to tap", () => {
		const written = "Changed [the **parser**](src/lib/parser.ts#L12) and [README.md](README.md).";
		const drawn = row("agent", written);
		expect(drawn.querySelector(".chat__p")?.textContent).toBe(
			"Changed [the parser](src/lib/parser.ts#L12) and [README.md](README.md).",
		);
		expect(drawn.querySelector(".chat__p strong")?.textContent).toBe("parser");
		expect(drawn.querySelector(".chat__link")).toBeNull();
	});

	it("draws emphasis, and a link the system browser opens, never an anchor", () => {
		const drawn = row("agent", "It is _done_: see [the policy](https://example.com/policy).");
		expect(drawn.querySelector("em")?.textContent).toBe("done");
		expect(drawn.querySelector("a")).toBeNull();
		const link = drawn.querySelector(".chat__link") as HTMLButtonElement;
		expect(link.textContent).toBe("the policy");
		link.click();
		expect(openExternal).toHaveBeenCalledWith("https://example.com/policy");
	});

	it("says why a link did not open, beside it, until the next tap", async () => {
		const drawn = row("agent", "See [the policy](https://example.com/policy).");
		const link = drawn.querySelector(".chat__link") as HTMLButtonElement;
		vi.mocked(openExternal).mockResolvedValueOnce("Not allowed to open url");
		link.click();
		await vi.waitFor(() => expect(drawn.querySelector('[role="status"]')).not.toBeNull());
		expect(drawn.querySelector('[role="status"]')?.textContent).toBe(
			t("링크를 열지 못했습니다: {message}", { message: "Not allowed to open url" }),
		);
		link.click();
		await vi.waitFor(() => expect(drawn.querySelector('[role="status"]')).toBeNull());
	});

	it("leaves any address but the web as its words, with nothing to tap", () => {
		const drawn = row("agent", "[x](javascript:alert(1)) [mail](mailto:a@b.c) [file](/etc/passwd)");
		expect(drawn.querySelector(".chat__link")).toBeNull();
		expect(drawn.querySelector(".chat__p")?.textContent).toBe("[x](javascript:alert(1)) mail [file](/etc/passwd)");
	});

	it("reads emphasis, but never inside a word", () => {
		expect(row("agent", "It is _done_ and *checked*.").querySelectorAll("em")).toHaveLength(2);
		expect(row("agent", "call snake_case_name or 2 * 3 * 4").querySelector("em")).toBeNull();
	});

	it("keeps a nested quote inside its numbered item and continues the list", () => {
		const drawn = row("agent", "3. item\n    > outer\n    > > inner\n4. next");
		const list = drawn.querySelector("ol.chat__list-block");
		expect(list?.getAttribute("start")).toBe("3");
		expect(list?.querySelectorAll(":scope > li")).toHaveLength(2);
		const quote = list?.querySelector("li:first-child > blockquote.chat__quote");
		expect(quote?.querySelector(":scope > .chat__p")?.textContent).toBe("outer");
		expect(quote?.querySelector(":scope > blockquote.chat__quote")?.textContent).toBe("inner");
		expect(drawn.querySelectorAll("blockquote")).toHaveLength(2);
		expect(drawn.textContent).not.toContain(">");
	});

	it("draws Markdown quote blocks with inset blockquote elements and no raw > (#2321)", () => {
		const drawn = row(
			"agent",
			[
				"Summary:",
				"> `pnpm changelog` failed: no tag for 0.2.",
				"> Check **release** tags.",
			].join("\n"),
		);
		const quotes = drawn.querySelectorAll("blockquote.chat__quote");
		expect(quotes).toHaveLength(1);
		expect(quotes[0].querySelector("br")).not.toBeNull();
		expect(quotes[0].textContent).toContain("pnpm changelog failed: no tag for 0.2.");
		expect(quotes[0].textContent).toContain("Check release tags.");
		expect(quotes[0].querySelector("code.chat__inline-code")?.textContent).toBe("pnpm changelog");
		expect(quotes[0].querySelector("strong")?.textContent).toBe("release");
		expect(quotes[0].textContent).not.toContain(">");

		// A quote in a quote has its own bar; a deeper one joins it.
		const nested = row("agent", "> outer\n> > inner\n> > > deeper");
		expect(nested.querySelectorAll("blockquote.chat__quote")).toHaveLength(2);
		expect(nested.querySelector("blockquote > blockquote")?.textContent).toBe("innerdeeper");
		expect(nested.textContent).not.toContain(">");
	});
});
