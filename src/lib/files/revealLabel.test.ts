import { describe, expect, it } from "vitest";
import { revealLabel } from "@/lib/files/revealLabel";
import { t } from "@/lib/i18n";

describe("revealLabel", () => {
	it("names Finder on macOS", () => {
		expect(revealLabel("macos")).toBe(t("files.reveal.finder"));
	});

	it("names Explorer on Windows", () => {
		expect(revealLabel("windows")).toBe(t("files.reveal.explorer"));
	});

	it("names the file's folder on Linux, and where the platform is unknown", () => {
		expect(revealLabel("linux")).toBe(t("files.reveal.folder"));
		expect(revealLabel("unknown")).toBe(t("files.reveal.folder"));
	});

	it("never names Finder away from macOS", () => {
		for (const platform of ["windows", "linux", "unknown"] as const) {
			expect(revealLabel(platform)).not.toBe(revealLabel("macos"));
		}
	});
});
