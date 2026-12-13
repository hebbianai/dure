/** The line that names an Agent pane's identities: `dure client pane state`
 * prints it and the copy-details button copies it, for Terminal and Chat. */
export function agentPaneContext({
	agentId,
	paneId,
	sessionId,
	conversationId,
}: {
	readonly agentId: string;
	readonly paneId: string;
	readonly sessionId: string;
	readonly conversationId?: string;
}): string {
	return [
		`agent=${agentId}`,
		`pane=${paneId}`,
		`session=${sessionId}`,
		...(conversationId ? [`conversation=${conversationId}`] : []),
	].join(" ");
}
