import assert from "node:assert/strict";
import test from "node:test";

import { errorDetail, errorReason } from "./error-reason.mjs";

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

test("the runtime's own failures keep their reason and their words", () => {
	const error = new Error("dure_claude_runtime_provision_no_room");
	error.detail = "Claude's chat runtime needs 308 MB\nin this host's home.";

	assert.equal(errorReason(error), "runtime_provision_no_room");
	assert.equal(errorDetail(error), "Claude's chat runtime needs 308 MB in this host's home.");
	assert.equal(errorDetail(Object.assign(new Error("x"), { detail: "y".repeat(600) })).length, 512);
	assert.equal(errorDetail(new Error("x")), null);
});
