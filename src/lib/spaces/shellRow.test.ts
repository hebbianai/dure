import { describe, expect, it } from "vitest";
import { t } from "@/lib/i18n";
import { PROVIDERS } from "@/types";
import { shellRowState, shellRowTitle } from "./shellRow";

describe("a plain shell row's title", () => {
	it("names the SSH target, else the provider, else the folder", () => {
		expect(
			shellRowTitle({ sshTarget: "build-box", provider: "claude", cwd: "/app" }),
		).toBe("build-box");
		expect(shellRowTitle({ provider: "claude", cwd: "/app" })).toBe(
			PROVIDERS.claude.label,
		);
		expect(shellRowTitle({ provider: null, cwd: "/work/app" })).toBe("app");
		expect(shellRowTitle({ provider: null, cwd: "" })).toBe(
			t("spaces.session.shell"),
		);
	});
});

describe("a plain shell row's mark", () => {
	it("rests while it runs and nothing reports on it", () => {
		expect(shellRowState({})).toBe("waiting");
	});

	it("shows the Host's state for the provider running in it", () => {
		expect(shellRowState({ displayState: "working" })).toBe("working");
		expect(shellRowState({ displayState: "blocked" })).toBe("blocked");
	});

	it("is hollow once its session ended, whatever was last reported", () => {
		expect(shellRowState({ sessionEnded: true })).toBe("exited");
		expect(
			shellRowState({ displayState: "working", sessionEnded: true }),
		).toBe("exited");
	});
});
