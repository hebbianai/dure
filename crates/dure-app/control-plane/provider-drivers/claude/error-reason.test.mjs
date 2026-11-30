import assert from "node:assert/strict";
import test from "node:test";

import { errorReason } from "./error-reason.mjs";

test("errorReason surfaces adapter reasons and sanitizes unexpected messages", () => {
	// Adapter failures (agent-sdk-query) must reach the runtime journal as
	// their own reason, not collapse into a bare "internal_error".
	assert.equal(
		errorReason(new Error("dure_claude_agent_sdk_spawn_arguments_invalid")),
		"spawn_arguments_invalid",
	);
	assert.equal(
		errorReason(new Error("dure_claude_sdk_host_effort_invalid")),
		"effort_invalid",
	);
	// Unexpected exceptions stay bounded but keep their one diagnostic fact.
	assert.equal(
		errorReason(new TypeError("Cannot read properties of undefined (reading 'x')")),
		"internal_error_cannot_read_properties_of_undefined_reading_x",
	);
	assert.equal(errorReason({ message: 42 }), "internal_error");
});
