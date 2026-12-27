import { useCallback, useEffect, useRef, useState } from "react";
import type { NativeAgentPromptSent } from "@/lib/agents/chat/nativeAgentDraft";
import { useQuickPrompt } from "@/lib/quickMessage/quickMessagePrompt";

// What every composer the main window runs for the quick message box (#3098)
// does with its port: a terminal agent's (QuickMessagePromptSender.tsx) and a
// Chat agent's (QuickMessageChatSender.tsx).

/** Takes its port back when the composer that handed it goes. */
export function useQuickPromptPortReturned(row: string) {
	useEffect(
		() => () => {
			const prompt = useQuickPrompt.getState();
			if (prompt.port?.row === row) prompt.hand(undefined);
		},
		[row],
	);
}

/** The composer's Send as the host asks for it. The host writes the box's
 * words into the draft and asks for Send at once: `send`, the composer's
 * own, runs after the render that shows that draft, as the composer's Send
 * runs on the draft it shows. A Send it was asked for and never ran, the
 * composer gone, took nothing. */
export function useQuickPromptSubmit(
	send: () => Promise<NativeAgentPromptSent | undefined>,
): () => Promise<NativeAgentPromptSent | undefined> {
	const latest = useRef(send);
	latest.current = send;
	const [asked, setAsked] = useState(0);
	const [asking] = useState<((sent: NativeAgentPromptSent | undefined) => void)[]>(() => []);
	useEffect(() => {
		if (asked === 0) return;
		const answer = asking.splice(0);
		void latest.current().then(
			(sent) => {
				for (const each of answer) each(sent);
			},
			() => {
				for (const each of answer) each(undefined);
			},
		);
	}, [asked, asking]);
	useEffect(
		() => () => {
			for (const each of asking.splice(0)) each(undefined);
		},
		[asking],
	);
	return useCallback(
		() =>
			new Promise<NativeAgentPromptSent | undefined>((resolve) => {
				asking.push(resolve);
				setAsked((count) => count + 1);
			}),
		[asking],
	);
}
