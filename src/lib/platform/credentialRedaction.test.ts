import { describe, expect, it } from "vitest";
import { REDACTED, redactCredentials } from "@/lib/platform/credentialRedaction";

describe("redactCredentials", () => {
	it("replaces bearer and basic credentials, known token shapes and JWTs", () => {
		expect(redactCredentials("Authorization failed: Bearer abc.DEF-123")).toBe(
			`Authorization failed: ${REDACTED}`,
		);
		expect(redactCredentials("proxy said Basic dXNlcjpwYXNz")).toBe(`proxy said ${REDACTED}`);
		expect(redactCredentials("export OPENAI_KEY_VALUE sk-proj1234567890abcdef")).toBe(
			`export OPENAI_KEY_VALUE ${REDACTED}`,
		);
		expect(redactCredentials("gh auth: ghp_ABCDEFGH12345678 rejected")).toBe(
			`gh auth: ${REDACTED} rejected`,
		);
		expect(
			redactCredentials("session eyJhbGciOiJIUzI1.eyJzdWIiOiIxMjM0.SflKxwRJSMeKKF2Q"),
		).toBe(`session ${REDACTED}`);
	});

	it("replaces the value of a credential assignment and keeps its name", () => {
		expect(redactCredentials("zsh: .zshrc:4: ANTHROPIC_API_KEY=abc123 not valid")).toBe(
			`zsh: .zshrc:4: ANTHROPIC_API_KEY="${REDACTED}" not valid`,
		);
		expect(redactCredentials('{"password": "hunter2", "user": "dure"}')).toBe(
			`{"password": "${REDACTED}", "user": "dure"}`,
		);
	});

	it("leaves no stray bracket when a token rule already replaced the value", () => {
		expect(redactCredentials("OPENAI_API_KEY=sk-live1234567890 not found")).toBe(
			`OPENAI_API_KEY="${REDACTED}" not found`,
		);
		expect(redactCredentials("Authorization: Bearer abc.DEF-123")).toBe(
			`Authorization: "${REDACTED}"`,
		);
	});

	// A diagnostic a person reads names where to look; only secrets go.
	it("keeps paths, commands and ordinary words", () => {
		const text =
			"/Users/dure/.local/bin/opencode resolves through a broken symlink; missing target: /Users/dure/.opencode/bin/opencode";
		expect(redactCredentials(text)).toBe(text);
		expect(redactCredentials("qwen --version exited with exit status: 1")).toBe(
			"qwen --version exited with exit status: 1",
		);
	});
});
