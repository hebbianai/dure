import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import {
	captureEnvelope,
	DESIGN_MODE_MESSAGE,
	encodeHashChunks,
} from "@/lib/design/designModeChannel";

/** The fixture chunks the Rust decoder test parses. Read from its source so
 *  either side changing its format fails a test instead of losing captures. */
function rustDecoderFixtureChunks(): string[] {
	const source = readFileSync(
		new URL("../../../src-tauri/src/design_mode.rs", import.meta.url),
		"utf8",
	);
	const test = source.split(
		"fn decodes_real_multi_chunk_output_from_the_ts_encoder",
	)[1];
	const raw = test?.split("let raw = [")[1]?.split("];")[0] ?? "";
	return Array.from(raw.matchAll(/"(dure-dm:[^"]*)"/g), (match) => match[1]);
}

describe("captureEnvelope", () => {
	it("nonce와 kind를 담은 봉투를 만든다 — 해시 페이로드의 모양이다", () => {
		expect(captureEnvelope("n1", "pick", { a: 1 })).toEqual({
			type: DESIGN_MODE_MESSAGE,
			nonce: "n1",
			kind: "pick",
			body: { a: 1 },
		});
	});
});

describe("encodeHashChunks", () => {
	it("짧은 페이로드는 한 조각", () => {
		expect(encodeHashChunks("n1", "hello")).toEqual(["dure-dm:n1:0:1:hello"]);
	});

	it("빈 페이로드도 한 조각을 보낸다 — 0조각이면 앱이 영원히 기다린다", () => {
		expect(encodeHashChunks("n1", "")).toEqual(["dure-dm:n1:0:1:"]);
	});

	it("긴 페이로드를 상한마다 자르고 순서와 전체 수를 적는다", () => {
		const chunks = encodeHashChunks("n2", "a".repeat(250), 100);
		expect(chunks).toEqual([
			`dure-dm:n2:0:3:${"a".repeat(100)}`,
			`dure-dm:n2:1:3:${"a".repeat(100)}`,
			`dure-dm:n2:2:3:${"a".repeat(50)}`,
		]);
	});

	// Rust 디코더 테스트가 고정해 둔 조각과 바이트 단위로 같아야 한다.
	it("Rust 디코더가 복원하는 고정 조각을 그대로 만든다", () => {
		const fixture = rustDecoderFixtureChunks();
		expect(fixture).toHaveLength(2);
		const payload = JSON.stringify(
			captureEnvelope("N", "pick", {
				captured: {
					label: 'button.save — "저장"',
					html: '<button class="a">저장 & 취소</button>',
					note: "줄바꿈\n포함",
					pad: "x".repeat(1500),
				},
			}),
		);
		expect(encodeHashChunks("N", payload)).toEqual(fixture);
	});
});
