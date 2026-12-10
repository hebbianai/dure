import { describe, expect, it } from "vitest";
import { hasBracketedParticle } from "./koreanParticles";

describe("hasBracketedParticle", () => {
	it.each([
		"{name}을(를) 동결할까요?",
		"{app}이(가) 보고했습니다.",
		"{name}(으)로 전환",
		"{agent}은(는) 멘션을 받지 않습니다.",
		"{name}과(와) 모든 기록",
		"{name}(이)라는 이름",
		"{name}을（를） 지웁니다",
		"{name} (으)로 전환",
	])("finds the hedge in %s", (text) => {
		expect(hasBracketedParticle(text)).toBe(true);
	});

	it.each([
		"‘{name}’ 워크스페이스를 동결할까요?",
		"이 터미널의 {app}에서 보고했습니다.",
		"표시 이름 (선택)",
		"제한 시간(초)",
		"PostHog(미국)를 통해 공유합니다.",
		"{name}(@{handle}) 님과 이름이 같습니다.",
		"(가) 첫째 조건",
		"조건: (나) 둘째",
	])("passes %s", (text) => {
		expect(hasBracketedParticle(text)).toBe(false);
	});
});
