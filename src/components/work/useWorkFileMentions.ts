import { useEffect, useMemo, useRef, useState } from "react";
import type { NativeSearchFileContext } from "@/lib/search/nativeSearchCatalog";
import {
	type NativeSearchSourceExecutor,
	searchNativeFiles,
} from "@/lib/search/nativeSearchSources";
import type { DirectConversation } from "@/lib/team/direct/directConversations";
import {
	type WorkFileMentionCandidate,
	fileMentionCandidates,
	fileMentionQueryAt,
	workFileSearchContext,
} from "@/lib/work/workFileMention";
import { runWorkspaceCommand } from "@/lib/workspace/workspaceCommand";
import { useStore } from "@/store";
import type { Agent } from "@/types";

const DEFAULT_DEBOUNCE_MS = 120;
const FILE_MENTION_LIMIT = 12;

const defaultExecutor: NativeSearchSourceExecutor = {
	local: (command) => runWorkspaceCommand({ source: "local" }, command),
	ssh: (hostId, command) =>
		runWorkspaceCommand({ source: "ssh", hostId }, command),
};

/** Async `@` file search for a single Work direct conversation checkout.
 * Never scans on an empty prompt, a bare `@`, or while IME composition is
 * active, and discards any delayed response whose context or query changed. */
export function useWorkFileMentions({
	context,
	text,
	caret,
	composing,
	enabled = true,
	executor = defaultExecutor,
	debounceMs = DEFAULT_DEBOUNCE_MS,
}: {
	context?: NativeSearchFileContext;
	text: string;
	caret: number;
	composing: boolean;
	enabled?: boolean;
	executor?: NativeSearchSourceExecutor;
	debounceMs?: number;
}) {
	const query =
		enabled && !composing && context
			? fileMentionQueryAt(text, caret)
			: undefined;
	const contextId = context?.id;
	const queryText = query?.query;
	const requestSequence = useRef(0);
	const [resolved, setResolved] = useState<{
		readonly contextId: string;
		readonly query: string;
		readonly items: readonly WorkFileMentionCandidate[];
	} | null>(null);

	useEffect(() => {
		const sequence = ++requestSequence.current;
		if (!context || !contextId || !queryText) {
			setResolved(null);
			return;
		}
		let cancelled = false;
		const run = () => {
			void searchNativeFiles(
				[context],
				queryText,
				executor,
				FILE_MENTION_LIMIT,
				1,
			)
				.then((items) => {
					if (cancelled || sequence !== requestSequence.current) return;
					setResolved({
						contextId,
						query: queryText,
						items: fileMentionCandidates(
							context,
							items,
							queryText,
							FILE_MENTION_LIMIT,
						),
					});
				})
				.catch(() => {
					if (cancelled || sequence !== requestSequence.current) return;
					setResolved({ contextId, query: queryText, items: [] });
				});
		};
		if (debounceMs <= 0) {
			run();
			return () => {
				cancelled = true;
			};
		}
		const timer = setTimeout(run, debounceMs);
		return () => {
			cancelled = true;
			clearTimeout(timer);
		};
	}, [context, contextId, queryText, executor, debounceMs]);

	const items =
		query &&
		contextId &&
		resolved?.contextId === contextId &&
		resolved.query === query.query
			? resolved.items
			: [];

	return { query, items };
}

/** Cluster hook resolving the explicit local or SSH checkout context for
 * `@` project-file search in a Work direct conversation (#3326). */
export function useWorkAgentFileContext(
	agent: Agent | undefined,
	direct?: DirectConversation,
): NativeSearchFileContext | undefined {
	const project = useStore((state) =>
		agent ? state.projects.find((each) => each.id === agent.projectId) : undefined,
	);
	const sshHosts = useStore((state) => state.sshHosts);
	return useMemo(
		() => workFileSearchContext(agent, project, direct, sshHosts),
		[agent, project, direct, sshHosts],
	);
}
