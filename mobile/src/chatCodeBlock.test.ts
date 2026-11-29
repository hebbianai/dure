import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { COPY_FEEDBACK_MS } from "@/lib/ui/copyFeedback";
import iconCheck from "./assets/icon-check.svg";
import iconCopy from "./assets/icon-copy.svg";
import { type CopyText, codeBlock } from "./chatCodeBlock";
import { t } from "./i18n";

const LONG_COMMAND =
	"pnpm --dir mobile exec vitest run src/chatCodeBlock.test.ts --reporter=verbose --no-file-parallelism --testTimeout=60000";
const MULTI_LINE = "cd mobile\n  pnpm install --frozen-lockfile\n\tpnpm test";

/** The glyph a button shows: the copy mark, or the check after a copy. */
function shown(block: HTMLElement): "copy" | "check" {
	const source = button(block)
		.querySelector<HTMLElement>(".glyph")
		?.style.getPropertyValue("--glyph");
	if (source === `url("${iconCheck}")`) return "check";
	if (source === `url("${iconCopy}")`) return "copy";
	throw new Error(`no glyph: ${source}`);
}

function button(block: HTMLElement): HTMLButtonElement {
	const found = block.querySelector<HTMLButtonElement>(
		"button.chat__code-copy",
	);
	if (!found) throw new Error("no copy button");
	return found;
}

async function press(block: HTMLElement): Promise<void> {
	button(block).click();
	await vi.advanceTimersByTimeAsync(0);
}

/** Each test copies its own text, so the last copy of one never reaches the next. */
let tests = 0;
const unique = (text: string) => `${text} # ${tests}`;

beforeEach(() => {
	tests += 1;
	vi.useFakeTimers();
});

afterEach(() => {
	vi.useRealTimers();
});

describe("a fenced code block", () => {
	it.each([
		["a long single-line command", LONG_COMMAND],
		["a multi-line block", MULTI_LINE],
	])("copies %s exactly as written", async (_name, text) => {
		const copyText = vi.fn<CopyText>(async () => true);
		const block = codeBlock(text, copyText);

		expect(block.querySelector("pre.chat__code code")?.textContent).toBe(text);
		await press(block);
		expect(copyText).toHaveBeenCalledExactlyOnceWith(text);
	});

	it("names its button and shows the copy mark before it is pressed", () => {
		const block = codeBlock(unique("ls"), async () => true);
		expect(button(block).getAttribute("aria-label")).toBe(t("chat.copyCode"));
		expect(button(block).type).toBe("button");
		expect(shown(block)).toBe("copy");
	});

	it("confirms a copy with the check, then goes back to the copy mark", async () => {
		const block = codeBlock(unique("ls"), async () => true);
		await press(block);
		expect(shown(block)).toBe("check");

		await vi.advanceTimersByTimeAsync(COPY_FEEDBACK_MS - 1);
		expect(shown(block)).toBe("check");
		await vi.advanceTimersByTimeAsync(1);
		expect(shown(block)).toBe("copy");
	});

	it("keeps the newest copy's full time when pressed again", async () => {
		const block = codeBlock(unique("ls"), async () => true);
		await press(block);
		await vi.advanceTimersByTimeAsync(COPY_FEEDBACK_MS - 100);
		await press(block);
		await vi.advanceTimersByTimeAsync(COPY_FEEDBACK_MS - 1);
		expect(shown(block)).toBe("check");
		await vi.advanceTimersByTimeAsync(1);
		expect(shown(block)).toBe("copy");
	});

	// The caller has said the clipboard refused; a check would claim otherwise.
	it("shows no check when the clipboard refuses, and takes back an earlier one", async () => {
		let takes = true;
		const block = codeBlock(unique("ls"), async () => takes);
		await press(block);
		expect(shown(block)).toBe("check");

		takes = false;
		await press(block);
		expect(shown(block)).toBe("copy");
	});

	// A chat redraws its rows on every change while an agent answers.
	it("still shows the check when the chat draws the block again", async () => {
		const text = unique("pnpm test");
		await press(codeBlock(text, async () => true));
		await vi.advanceTimersByTimeAsync(500);

		const redrawn = codeBlock(text, async () => true);
		expect(shown(redrawn)).toBe("check");
		expect(shown(codeBlock(unique("other"), async () => true))).toBe("copy");
		await vi.advanceTimersByTimeAsync(COPY_FEEDBACK_MS - 500);
		expect(shown(redrawn)).toBe("copy");
	});
});
