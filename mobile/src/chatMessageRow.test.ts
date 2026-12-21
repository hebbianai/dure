import { afterEach, describe, expect, it, vi } from "vitest";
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

describe("an agent's message", () => {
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
});
