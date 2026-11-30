/**
 * 주입된 픽커 → 앱 캡처 채널 (Design Mode B단계).
 *
 * 채널은 **페이지 URL 해시 하나**다. 원격 오리진 페이지는 Tauri IPC를 쓸 수 없고,
 * 우리 오리진 iframe을 끼워도 마찬가지다 — Tauri는 IPC 부트스트랩을
 * `for_main_frame_only: true`로만 주입한다(2.11.5 manager/webview.rs:159-197,
 * 실기로도 확인: 캡처 0건). 그래서 서브프레임에는 invoke가 존재하지 않는다.
 *
 * 남는 경로는 페이지가 **자기 URL 해시에 쓰고 앱이 그것을 읽는 것**이다. Rust가
 * webview URL을 폴링해 조각을 모은다. 페이지 URL을 오염시키는 대가가 있지만
 * 대안이 없다.
 *
 * nonce는 그대로 지킨다: 페이지의 다른 스크립트도 해시를 쓸 수 있으므로 우리가
 * 발급한 nonce가 아닌 조각은 버린다.
 */

export const DESIGN_MODE_MESSAGE = "dure:design-mode:capture:v1";

export interface CaptureEnvelope {
	type: typeof DESIGN_MODE_MESSAGE;
	nonce: string;
	kind: "pick" | "cancel" | "error";
	body: unknown;
}

export function captureEnvelope(
	nonce: string,
	kind: CaptureEnvelope["kind"],
	body: unknown,
): CaptureEnvelope {
	return { type: DESIGN_MODE_MESSAGE, nonce, kind, body };
}

// ── 해시 채널 인코더 ──────────────────────────────────────────────────────
// 디코딩은 Rust(src-tauri/src/design_mode.rs)가 webview URL을 폴링하며 한다.
// 형식이 갈라지면 조각이 영원히 미완성으로 남으므로, 테스트가 이 인코더의
// 출력을 Rust 디코더 테스트의 고정 조각과 대조한다.

/** 조각 하나의 최대 문자 수. WebKit의 URL 길이 여유를 보수적으로 잡는다. */
const HASH_CHUNK_LIMIT = 1200;

const HASH_PREFIX = "dure-dm";

export function encodeHashChunks(
	nonce: string,
	payload: string,
	limit = HASH_CHUNK_LIMIT,
): string[] {
	const encoded = encodeURIComponent(payload);
	const total = Math.max(1, Math.ceil(encoded.length / limit));
	const chunks: string[] = [];
	for (let index = 0; index < total; index += 1) {
		const data = encoded.slice(index * limit, (index + 1) * limit);
		chunks.push(`${HASH_PREFIX}:${nonce}:${index}:${total}:${data}`);
	}
	return chunks;
}
