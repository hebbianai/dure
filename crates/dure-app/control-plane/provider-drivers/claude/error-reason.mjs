const CONTRACT_PREFIXES = Object.freeze([
	"dure_claude_sdk_host_",
	"dure_claude_sdk_host_protocol_",
	"dure_claude_sdk_host_server_",
	"dure_claude_agent_sdk_",
	// Last, for the SDK's and the runtime's own errors: the reason says which.
	"dure_claude_",
]);

const MAX_DETAIL_LENGTH = 512;

/** An error's own one line for a person, or null. */
export function errorDetail(error) {
	const detail = error?.detail;
	if (typeof detail !== "string" || detail === "") return null;
	return detail.replace(/\p{Cc}+/gu, " ").slice(0, MAX_DETAIL_LENGTH).toWellFormed();
}

/** One bounded token naming an error: a Dure contract error's own reason, or
 * a sanitized form of any other message. A host reply and the reason a
 * session ended name the same failure the same way. */
export function errorReason(error) {
	if (typeof error?.message !== "string") return "internal_error";
	for (const prefix of CONTRACT_PREFIXES) {
		if (error.message.startsWith(prefix)) {
			const reason = error.message.slice(prefix.length);
			if (/^[a-z0-9_]{1,64}$/u.test(reason)) return reason;
		}
	}
	// An unrecognized exception still travels as a bounded token: masking it
	// as a bare "internal_error" hides the one fact an operator needs.
	const sanitized = error.message
		.toLowerCase()
		.replace(/[^a-z0-9_]+/gu, "_")
		.replace(/^_+|_+$/gu, "")
		.slice(0, 48);
	return sanitized ? `internal_error_${sanitized}` : "internal_error";
}
