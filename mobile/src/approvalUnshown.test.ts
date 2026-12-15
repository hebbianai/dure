import { describe, expect, it, vi } from "vitest";
import type { AgentApprovalRequest } from "@/lib/agents/approvalRequest";
import { allowShown, approvalUnshownLine } from "./approvalUnshown";
import { t } from "./i18n";

const answers = { choices: ["approve", "deny"], dialogName: "approve" } as const;

describe("the line of a card that does not show its whole request", () => {
	it("says what is missing on a real button that opens the terminal", () => {
		const requests: [AgentApprovalRequest, string][] = [
			[{ toolName: "Write", summary: "/tmp/a.ts", ...answers }, "chat.approval.unshown.file_change"],
			[{ toolName: "WebFetch", summary: "https://example.com", ...answers }, "chat.approval.unshown.other"],
		];
		for (const [request, key] of requests) {
			const openTerminal = vi.fn();
			const line = approvalUnshownLine(request, openTerminal);
			expect(line?.tagName).toBe("BUTTON");
			expect(line?.type).toBe("button");
			// Its words are its name; the chevron beside them says nothing.
			expect(line?.textContent).toBe(t(key));
			expect(line?.querySelector(".glyph")?.getAttribute("aria-hidden")).toBe("true");
			// It answers nothing, so no card holds it.
			expect(line?.disabled).toBe(false);
			line?.click();
			expect(openTerminal).toHaveBeenCalledOnce();
		}
	});

	it("is absent where the card shows the whole request or only leads to the terminal", () => {
		const openTerminal = vi.fn();
		for (const request of [
			{ toolName: "Bash", summary: "npm test", ...answers, whole: true as const },
			{ toolName: "Write", summary: "/tmp/a.ts", choices: [] },
		]) {
			expect(approvalUnshownLine(request, openTerminal)).toBeUndefined();
		}
	});
});

describe("what goes with an answer", () => {
	it("says what the card said beside its Allow, and nothing with a Deny", () => {
		const whole = { toolName: "Bash", summary: "npm test", ...answers, whole: true as const };
		const write = { toolName: "Write", summary: "/tmp/a.ts", ...answers };
		expect(allowShown(whole, "approve")).toEqual({ scope: "once" });
		expect(allowShown(write, "approve")).toEqual({ scope: "once", partial: true });
		expect(allowShown(whole, "approve_always")).toEqual({ scope: "always" });
		// "Always allow" names the rule its card showed (#2078).
		expect(
			allowShown({ ...whole, alwaysRule: "Bash(*)" }, "approve_always"),
		).toEqual({ scope: "always", rule: "Bash(*)" });
		expect(allowShown({ ...whole, alwaysRule: "Bash(*)" }, "approve")).toEqual({
			scope: "once",
		});
		expect(allowShown(write, "deny")).toBeUndefined();
	});
});
