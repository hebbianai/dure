export function countQueuedMessages(
	read: (afterSequence: number) => Promise<unknown>,
	interactionSessionId: string,
): Promise<number | null>;
export function sameRemovalPreview(expected: unknown, current: object): boolean;
