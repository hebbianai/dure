/**
 * An agent's answer written in Markdown, in the page's language, for design
 * captures of how a conversation draws one (#3014): a heading, a numbered
 * list, a command to copy, a table wider than the phone, a quote, struck
 * words and a link.
 */
const FENCE = "```";

const ANSWERS = {
	en: [
		"## Sign-in fixed",
		"",
		"The refresh token was dropped when two windows signed in at once. **B** is in: everyone signs in again once.",
		"",
		"1. Pull main.",
		"2. Run the login suite:",
		"",
		`${FENCE}sh`,
		"pnpm test -- login",
		FENCE,
		"",
		"| Check | Result | Time | Notes |",
		"| --- | --- | ---: | --- |",
		"| Login suite | 42 passed | 38 s | runs on every push |",
		"| Two windows | ~~flaky~~ passes | 4 s | signs in from two windows at once, then reads the session cookie |",
		"| Release notes | added | — | under Fixes |",
		"",
		"> Old tokens stop working at the next sign-in.",
		"",
		"The change is in [PR #42](https://example.com/pull/42).",
	],
	ko: [
		"## 로그인 수정 완료",
		"",
		"두 창에서 동시에 로그인하면 갱신 토큰이 사라졌습니다. **B** 방식으로 고쳤고, 모두 한 번만 다시 로그인하면 됩니다.",
		"",
		"1. main을 받습니다.",
		"2. 로그인 테스트를 돌립니다:",
		"",
		`${FENCE}sh`,
		"pnpm test -- login",
		FENCE,
		"",
		"| 확인 | 결과 | 시간 | 메모 |",
		"| --- | --- | ---: | --- |",
		"| 로그인 테스트 | 42개 통과 | 38초 | 푸시마다 실행 |",
		"| 두 창 동시 로그인 | ~~불안정~~ 통과 | 4초 | 두 창에서 동시에 로그인한 뒤 세션 쿠키를 읽습니다 |",
		"| 릴리스 노트 | 추가함 | — | 수정 사항에 추가 |",
		"",
		"> 기존 토큰은 다음 로그인부터 쓰이지 않습니다.",
		"",
		"변경 사항은 [PR #42](https://example.com/pull/42)에 있습니다.",
	],
};

/** The answer, in the language the page set (`applyQaLanguage`). */
export function markdownAnswer(): string {
	return ANSWERS[document.documentElement.lang === "ko" ? "ko" : "en"].join("\n");
}

/** What the person asked it, in the same language. */
export function markdownQuestion(): string {
	return document.documentElement.lang === "ko"
		? "로그인 문제는 어떻게 됐어요?"
		: "Where are we on the sign-in bug?";
}
