import { describe, expect, it, vi } from "vitest";
import type { TeamMessage } from "@/lib/team/teamModel";
import { COPY_FEEDBACK_MS } from "@/lib/ui/copyFeedback";
import iconCheck from "./assets/icon-check.svg";
import iconCopy from "./assets/icon-copy.svg";
import { t } from "./i18n";
import {
	canCopyMessage,
	createReplyBar,
	createTalkCopy,
	replyButton,
	settledReplyTarget,
	talkMetaNodes,
	talkQuote,
	talkQuoteLine,
	talkQuoteText,
} from "./talkReply";

const AGENT = "prn-agent";
const ME = "prn-me";

const message = (seq: number, body: string, more: Partial<TeamMessage> = {}): TeamMessage => ({
	id: `m-${seq}`,
	conversation: "cnv-1",
	seq,
	author: AGENT,
	body,
	mentions: [],
	clientId: `c-${seq}`,
	createdAtMs: 1_000 * seq,
	replies: 0,
	...more,
});

const authorName = (principal: string) => (principal === AGENT ? "login-fix" : t("talk.you"));

describe("talkReply", () => {
	it("formats words, attachments, deleted, removed, earlier and sent secret quotes", () => {
		const messages = [
			message(1, "First update\nMore detail"),
			message(2, "", { attachments: [{ id: "a", name: "plan.pdf", mediaType: "application/pdf", bytes: 10, sha256: "00" }] }),
			message(3, "Gone", { deletedAtMs: 2_000 }),
			message(4, "Removed", { deletedAtMs: 2_000, shownAs: "removed" }),
			message(5, "Top secret label", { author: ME, clientId: `offer-${"a".repeat(32)}` }),
		];
		expect(talkQuoteText(talkQuote(messages, 1), authorName)).toBe("login-fix: First update");
		expect(talkQuoteText(talkQuote(messages, 2), authorName)).toBe("login-fix: plan.pdf");
		expect(talkQuoteText(talkQuote(messages, 3), authorName)).toBe(t("talk.deleted"));
		expect(talkQuoteText(talkQuote(messages, 4), authorName)).toBe(t("team.message.removed"));
		expect(talkQuoteText(talkQuote(messages, 99), authorName)).toBe(t("chat.quoteEarlier"));
		expect(talkQuoteText(talkQuote(messages, 5), authorName)).toBe(`${t("talk.you")}: ${t("talk.secret.value")}`);
	});

	it("renders a tappable button for live quotes and a blockquote when gone or non-interactive", () => {
		const onGo = vi.fn();
		const live = talkQuoteLine({ is: "words", seq: 1, author: AGENT, words: "Found it." }, authorName, onGo);
		expect(live.tagName).toBe("BUTTON");
		live.click();
		expect(onGo).toHaveBeenCalledTimes(1);

		const gone = talkQuoteLine({ is: "earlier" }, authorName, onGo);
		expect(gone.tagName).toBe("BLOCKQUOTE");
		expect(gone.classList.contains("talk__quote--gone")).toBe(true);
	});

	it("updates the removable reply bar in place, jumps on live quotes, and clears on dismiss", () => {
		const onGo = vi.fn();
		const onClear = vi.fn();
		const bar = createReplyBar({ onGo, onClear });
		expect(bar.root.hidden).toBe(true);

		bar.show({ seq: 2, quote: { is: "words", seq: 2, author: AGENT, words: "Pick A or B." }, authorName });
		expect(bar.root.hidden).toBe(false);
		const quoteBtn = bar.root.querySelector<HTMLButtonElement>(".talk__reply-bar-quote")!;
		const clearBtn = bar.root.querySelector<HTMLButtonElement>(".talk__reply-bar-clear")!;
		expect(quoteBtn.textContent).toBe("login-fix: Pick A or B.");
		expect(quoteBtn.disabled).toBe(false);
		quoteBtn.click();
		expect(onGo).toHaveBeenCalledWith(2);

		bar.show({ seq: 2, quote: { is: "earlier" }, authorName });
		expect(quoteBtn.textContent).toBe(t("chat.quoteEarlier"));
		expect(quoteBtn.disabled).toBe(true);
		quoteBtn.click();
		expect(onGo).toHaveBeenCalledTimes(1);

		clearBtn.click();
		expect(onClear).toHaveBeenCalledTimes(1);

		bar.show(undefined);
		expect(bar.root.hidden).toBe(true);
	});

	it("marks the Reply button with sequence, accessible name, and active state", () => {
		const onClick = vi.fn();
		const button = replyButton(4, true, onClick);
		expect(button.dataset.replySeq).toBe("4");
		expect(button.getAttribute("aria-label")).toBe(t("team.message.answer"));
		expect(button.getAttribute("aria-pressed")).toBe("true");
		expect(button.textContent).toBe("");
		button.click();
		expect(onClick).toHaveBeenCalledTimes(1);
	});

	it("keeps a reply target while text or files remain and clears a settled target when empty", () => {
		expect(settledReplyTarget(1, 1, true)).toBe(1);
		expect(settledReplyTarget(1, 1, false)).toBeUndefined();
		expect(settledReplyTarget(2, 1, false)).toBe(2);
		expect(settledReplyTarget(2, 1, true)).toBe(2);
		expect(settledReplyTarget(undefined, 1, true)).toBeUndefined();
	});

	it("checks whole-message copy eligibility across live, empty, deleted, removed, and secret messages", () => {
		expect(canCopyMessage(message(1, "Plain text."), false)).toBe(true);
		expect(canCopyMessage(message(2, "   "), false)).toBe(false);
		expect(canCopyMessage(message(3, "Gone.", { deletedAtMs: 1_000 }), false)).toBe(false);
		expect(canCopyMessage(message(4, "Removed.", { shownAs: "removed" }), false)).toBe(false);
		expect(canCopyMessage(message(5, "Secret value."), true)).toBe(false);
		expect(
			canCopyMessage(
				message(6, "Needs token.", {
					ask: {
						state: "open",
						response: { kind: "secret", label: "Token", name: "TOKEN", command: "npm publish", folder: "/app" },
					},
				}),
				false,
			),
		).toBe(false);
		expect(
			canCopyMessage(
				message(7, "Needs key.", { ask: { state: "answered", response: { kind: "secretElsewhere" } } }),
				false,
			),
		).toBe(false);
	});

	it("copies whole message text with in-place check feedback that survives redraws and reverts", async () => {
		vi.useFakeTimers();
		try {
			const copyText = vi.fn(async () => true);
			const copy = createTalkCopy(copyText, () => Date.now());
			const first = copy.button("m-1", "Line one\n\nLine two");
			expect(first.getAttribute("aria-label")).toBe(t("common.copy"));
			expect(first.innerHTML).toContain(iconCopy);
			expect(first.dataset.copied).toBeUndefined();

			first.click();
			await vi.waitFor(() => expect(copyText).toHaveBeenCalledExactlyOnceWith("Line one\n\nLine two"));
			expect(first.dataset.copied).toBe("true");
			expect(first.innerHTML).toContain(iconCheck);

			// Redrawing within COPY_FEEDBACK_MS preserves the check icon.
			vi.advanceTimersByTime(COPY_FEEDBACK_MS - 100);
			const redrawn = copy.button("m-1", "Line one\n\nLine two");
			expect(redrawn.dataset.copied).toBe("true");
			expect(redrawn.innerHTML).toContain(iconCheck);

			// After COPY_FEEDBACK_MS elapses, the icon reverts to Copy.
			vi.advanceTimersByTime(100);
			expect(redrawn.dataset.copied).toBeUndefined();
			expect(redrawn.innerHTML).toContain(iconCopy);

			// A refused clipboard write does not show the check icon.
			copyText.mockResolvedValueOnce(false);
			redrawn.click();
			await vi.waitFor(() => expect(copyText).toHaveBeenCalledTimes(2));
			expect(redrawn.dataset.copied).toBeUndefined();
			expect(redrawn.innerHTML).toContain(iconCopy);

			copy.dispose();
		} finally {
			vi.useRealTimers();
		}
	});

	it("orders Copy before Reply in .talk__actions beside the caption for agent and user rows", () => {
		const caption = document.createElement("div");
		const copyBtn = createTalkCopy(async () => true).button("m-1", "Hi");
		const replyBtn = replyButton(1, false, () => {});

		const agentNodes = talkMetaNodes("agent", caption, copyBtn, replyBtn);
		expect(agentNodes[0]).toBe(caption);
		expect((agentNodes[1] as HTMLElement).className).toBe("talk__actions");
		expect([...(agentNodes[1] as HTMLElement).children]).toEqual([copyBtn, replyBtn]);

		const userNodes = talkMetaNodes("user", caption, copyBtn, replyBtn);
		expect((userNodes[0] as HTMLElement).className).toBe("talk__actions");
		expect([...(userNodes[0] as HTMLElement).children]).toEqual([copyBtn, replyBtn]);
		expect(userNodes[1]).toBe(caption);
	});
});
