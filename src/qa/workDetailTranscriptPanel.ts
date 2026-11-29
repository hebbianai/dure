import { createElement } from "react";
import { createRoot } from "react-dom/client";
import { TranscriptContents } from "@/components/agents/chat/AgentChatTimelineRows";
import { useChatContentTypography } from "@/components/agents/chat/useChatContentTypography";
import type {
	AgentTimelineItemBodyV1,
	AgentTimelinePageV1,
} from "@/lib/agents/chat/agentConversationContract";

/** Turns a native transcript cannot show in the Work detail, because a
 * provider transcript has no turn timestamps:
 * - one completed in seconds whose answer ends in a full-width code block,
 *   so its copy control sits in the answer's gutter;
 * - one that worked two and a half minutes, so it keeps a footer row and its
 *   copy control ends that row;
 * - one that failed, so its footer says so.
 * The first answer ends in a code block as wide as the column, and the others
 * end in long paragraphs. */
const TURNS: readonly {
	prompt: string;
	answer: string;
	workedMs: number;
	end: "turn_completed" | "turn_failed";
}[] = [
	{
		prompt: "Which files still read the old billing flags?",
		answer:
			"Four modules still import the old names, and the alias logs each of them once per process start, so the release notes can list them:\n\n```\nsrc/billing/flags.ts  src/billing/invoice.ts  src/billing/refunds.ts  src/billing/trials.ts\n```",
		workedMs: 3_000,
		end: "turn_completed",
	},
	{
		prompt: "Run the whole suite twice to check nothing is flaky.",
		answer:
			"Both runs passed with 1,284 tests each, in four minutes thirty and four minutes twenty-two, and no test changed its result between the two runs, so nothing in this suite looks flaky today, including the snapshot tests that rebuilt their fixtures.",
		workedMs: 150_000,
		end: "turn_completed",
	},
	{
		prompt: "Deploy the preview environment.",
		answer:
			"The preview deploy started, built the container and pushed it, but the cluster refused the new revision because its quota for preview namespaces is already used up by older previews nobody closed.",
		workedMs: 40_000,
		end: "turn_failed",
	},
];

function transcriptPage(): AgentTimelinePageV1 {
	const rows: AgentTimelinePageV1["rows"] = [];
	const push = (
		turnId: string,
		createdAtMs: number,
		body: AgentTimelineItemBodyV1,
	) =>
		rows.push({
			cursor: { epoch: "qa-panel", sequence: rows.length + 1 },
			item: {
				itemId: `qa-panel:${rows.length + 1}`,
				turnId,
				clientMessageId: turnId,
				providerMessageId: null,
				body,
				createdAtMs,
			},
		});
	let at = 1_000;
	TURNS.forEach(({ prompt, answer, workedMs, end }, index) => {
		const turn = `qa-panel-turn-${index}`;
		push(turn, at, { type: "lifecycle", state: "turn_started", detail: null });
		push(turn, at, { type: "message", role: "user", markdown: prompt });
		push(turn, at + 1_000, {
			type: "message",
			role: "assistant",
			markdown: answer,
		});
		at += workedMs;
		push(turn, at, { type: "lifecycle", state: end, detail: null });
		at += 1_000;
	});
	return {
		binding: {
			schemaVersion: 1,
			interactionSessionId: "qa-panel",
			agentId: "qa-panel",
			providerId: "claude",
			executionProfile: { kind: "provider_default" },
			providerConversationRef: null,
			runtime: { runtimeGeneration: "qa", providerEpoch: "qa" },
			timelineEpoch: "qa-panel",
			bindingRevision: 1,
			historyComplete: true,
			createdAtMs: 1,
			updatedAtMs: 1,
		},
		rows,
		liveText: [],
		pendingRequests: [],
		activeTurn: null,
		recovery: null,
		latestFailure: null,
		goal: null,
		finalCursor: { epoch: "qa-panel", sequence: rows.length },
		hasMore: false,
	};
}

/** The real transcript component in the app's own type, as a 600px Work
 * column shows it: narrower than the chat's wide breakpoint, where its gaps
 * and gutters are tightest. */
function TranscriptPanel() {
	const { fontSize, lineHeight } = useChatContentTypography();
	return createElement(
		"div",
		{
			className:
				"@container/chat mx-auto flex h-full min-h-0 w-[600px] max-w-full flex-col",
			style: { fontSize, lineHeight },
		},
		createElement(TranscriptContents, {
			page: transcriptPage(),
			loadingOlder: false,
			onLoadOlder: async () => {},
		}),
	);
}

/** Covers `over`, a column's conversation, with a panel that renders those
 * turns. Returns the panel and how to remove it. */
export function mountTranscriptPanel(over: HTMLElement): {
	panel: HTMLElement;
	unmount: () => void;
} {
	const { left, top, width, bottom } = over.getBoundingClientRect();
	const panel = document.createElement("div");
	panel.dataset.qaTranscriptPanel = "";
	panel.className = "fixed flex flex-col bg-background";
	Object.assign(panel.style, {
		left: `${left}px`,
		top: `${top}px`,
		width: `${width}px`,
		height: `${bottom - top}px`,
		zIndex: "40",
	});
	document.body.append(panel);
	const root = createRoot(panel);
	root.render(createElement(TranscriptPanel));
	return {
		panel,
		unmount: () => {
			root.unmount();
			panel.remove();
		},
	};
}
