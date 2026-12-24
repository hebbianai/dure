// A delegated worker that waited for its folder starts, or doesn't, when the
// person answers on the card or their phone (#3460). The app lists the worker
// from the reply to its own request, so it sends that request again then.
import { useEffect, useRef } from "react";
import type { FolderQuestion } from "@/lib/ipc/dureFolderQuestions";
import { resumeInterruptedDelegateOnceIntents } from "@/lib/workflows/delegateOnceRuntime";

const delegations = (questions: readonly FolderQuestion[]) =>
	questions.flatMap(({ operationId, server }) =>
		server === undefined && operationId.startsWith("dispatch.") ? [operationId] : [],
	);

export function useAnsweredDelegations(questions: readonly FolderQuestion[]): void {
	const before = useRef<readonly string[]>([]);
	useEffect(() => {
		const waiting = delegations(questions);
		const answered = before.current.some((id) => !waiting.includes(id));
		before.current = waiting;
		if (answered) void resumeInterruptedDelegateOnceIntents();
	}, [questions]);
}
