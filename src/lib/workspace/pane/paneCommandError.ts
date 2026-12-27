export type PaneCommandErrorCode =
	| "invalid_request"
	| "pane_not_found"
	| "pane_ambiguous"
	| "pane_changed"
	| "space_not_found"
	| "pane_move_failed"
	| "agent_identity_conflict"
	| "agent_name_conflict"
	| "project_not_found"
	| "project_ambiguous"
	| "agent_reuse_not_found"
	| "agent_reuse_runtime_unavailable"
	| "request_expired";

export class PaneCommandError extends Error {
	constructor(
		readonly code: PaneCommandErrorCode,
		message: string,
	) {
		super(message);
		this.name = "PaneCommandError";
	}
}

/** A request needed a Space's own window, which was not open, and that window
 * did not come to show the Space in the time the request had. */
export function spaceWindowOpeningError(spaceId: string): PaneCommandError {
	return new PaneCommandError(
		"pane_not_found",
		`Space ${spaceId} is still opening in its own window; run the command again`,
	);
}

/** A Space has no pane surface until it is selected in its Dure window. */
export function spaceNotMountedError(spaceId: string): PaneCommandError {
	return new PaneCommandError(
		"pane_not_found",
		`desktop ${spaceId} is not mounted; open it with: dure client space show ${spaceId}`,
	);
}
