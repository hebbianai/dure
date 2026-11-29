import { describe, expect, it } from "vitest";
import { parseStartupGate } from "@/lib/agents/startupGate";

describe("parseStartupGate", () => {
	it("reads the sign-in gate beside a running input request", () => {
		expect(
			parseStartupGate({
				lifecycle: "running",
				attention: "input_required",
				startupGate: "login",
			}),
		).toBe("login");
	});

	it("drops a gate anywhere else, or one this client does not know", () => {
		for (const runtime of [
			{ lifecycle: "running", attention: "error", startupGate: "login" },
			{ lifecycle: "exited", attention: "input_required", startupGate: "login" },
			{ lifecycle: "running", attention: "input_required", startupGate: "trust_v9" },
			{ lifecycle: "running", attention: "input_required", startupGate: 1 },
			{ lifecycle: "running", attention: "input_required" },
		]) {
			expect(parseStartupGate(runtime)).toBeUndefined();
		}
	});
});
