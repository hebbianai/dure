import { describe, expect, it } from "vitest";
import { messageLanguage } from "./messageLanguage";

const KO = "설정 화면의 문장이 단어 중간에서 줄바꿈되지 않습니다.";
const JA = "設定画面の文章が単語の途中で折り返されません。";
const ZH = "设置页面中的文字不会在词语中间换行。";

describe("messageLanguage", () => {
	it("names Japanese and Chinese in a Korean page, which would give them keep-all", () => {
		expect(messageLanguage(JA, "ko")).toBe("ja");
		expect(messageLanguage(ZH, "ko")).toBe("zh");
		expect(messageLanguage(KO, "ko")).toBeUndefined();
	});

	it("names Korean in any other page, which would break it mid-word", () => {
		expect(messageLanguage(KO, "en")).toBe("ko");
		expect(messageLanguage(KO, "ja")).toBe("ko");
		expect(messageLanguage(KO, "zh")).toBe("ko");
	});

	it("leaves Japanese and Chinese to a page that already wraps them right", () => {
		expect(messageLanguage(JA, "en")).toBeUndefined();
		expect(messageLanguage(ZH, "ja")).toBeUndefined();
		// Kanji alone in a Japanese page stays Japanese, not Chinese.
		expect(messageLanguage("確認完了", "ja")).toBeUndefined();
	});

	it("does not read code", () => {
		const reply = [
			"ja와 zh 카탈로그의 대기 문구를 고쳤습니다.",
			"```ts",
			'"queue.waiting": "待機中のメッセージがあります。送信を待っています。",',
			'"queue.waiting": "有待发送的消息。正在等待发送。",',
			"```",
			"`設定を開く`도 확인했습니다.",
		].join("\n");
		expect(messageLanguage(reply, "ko")).toBeUndefined();
		expect(messageLanguage(reply, "en")).toBe("ko");
		expect(
			messageLanguage("Fixed the bug in `日本語.md`", "ko"),
		).toBeUndefined();
	});

	it("does not read ~~~ fences, indented code or links", () => {
		const quoted = (block: string) =>
			`설정 화면의 문구를 고쳤습니다.\n\n${block}\n\n확인 부탁드립니다.`;
		const japanese =
			"設定画面の文章が単語の途中で折り返されないように修正しました。";
		expect(
			messageLanguage(quoted(`~~~\n${japanese}\n~~~`), "ko"),
		).toBeUndefined();
		expect(messageLanguage(quoted(`    ${japanese}`), "ko")).toBeUndefined();
		expect(
			messageLanguage(
				"PR을 올렸습니다: https://github.com/hebbianai/dure/pull/1523",
				"en",
			),
		).toBe("ko");
	});

	it("keeps its answer while a reply streams in", () => {
		const reply =
			"설정은 `document.documentElement.lang` 에서 읽고, 줄바꿈 규칙도 거기서 정합니다.";
		for (let end = 1; end <= reply.length; end += 1)
			expect(messageLanguage(reply.slice(0, end), "en")).toBe("ko");
	});

	it("names Korean full of identifiers", () => {
		expect(
			messageLanguage(
				"useAppLanguage hook에서 document.documentElement.lang을 설정하고, SafeMarkdown component가 messageLang을 호출합니다. 테스트는 vitest로 돌렸습니다.",
				"en",
			),
		).toBe("ko");
	});

	it("follows the script most of the CJK text is in", () => {
		expect(messageLanguage("일본어로는 「ありがとう」라고 씁니다.", "en")).toBe(
			"ko",
		);
		expect(messageLanguage("김민수さんが設定画面を直しました。", "ko")).toBe(
			"ja",
		);
		expect(
			messageLanguage("대한민국(大韓民國)의 수도는 서울입니다.", "en"),
		).toBe("ko");
	});

	it("names nothing for Latin prose with a few CJK characters", () => {
		expect(
			messageLanguage("Renamed the menu to 設定を開く in the ja catalog", "ko"),
		).toBeUndefined();
		expect(
			messageLanguage("The ko string reads 설정 열기 now", "en"),
		).toBeUndefined();
		expect(
			messageLanguage("Fix the failing build on main", "ko"),
		).toBeUndefined();
		expect(messageLanguage("", "en")).toBeUndefined();
	});

	it("reads only the start of a long text", () => {
		const english = "word ".repeat(2_000);
		expect(messageLanguage(`${english}${KO}`, "en")).toBeUndefined();
		expect(
			messageLanguage(`${KO}${"설정 ".repeat(1_000)}${english}`, "en"),
		).toBe("ko");
	});
});
