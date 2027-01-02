import { ChevronDown } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { useLocalDayTick } from "@/components/spaces/useNowTick";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { Button } from "@/components/ui/button";
import {
	DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { t } from "@/lib/i18n";
import { useChannelsView } from "@/lib/team/channelsViewStore";
import type { ConversationKey, TeamMessage } from "@/lib/team/teamModel";
import { noticeText } from "@/lib/team/teamNotices";
import { showToast } from "@/lib/toast";
import { momentLabel } from "@/lib/ui/moment";
import { openQuestions, questionCountLabel, questionLine } from "@/lib/work/openQuestions";

/** Keep the latest message in view until the reader chooses a question. */
export function WorkOpenQuestions({ conversation, messages, count }: {
	conversation: ConversationKey;
	messages: readonly TeamMessage[];
	count: number;
}) {
	const { snapshot, actions } = useTeamChannels();
	const questions = useMemo(() => openQuestions(messages), [messages]);
	const first = messages[0]?.seq;
	const missing = questions.length < count && snapshot.earlier?.has(conversation) === true;
	const oldest = missing ? undefined : questions[0];
	const [menu, setMenu] = useState(false);
	const [pending, setPending] = useState(false);
	const reading = first !== undefined && missing && (pending || menu);
	const [pagesRead, setPagesRead] = useState(0);
	const goToMessage = useChannelsView((state) => state.goToMessage);
	const today = useLocalDayTick(menu);

	// Like TeamTimeline, wait for each read to settle. The snapshot changes
	// before showEarlier releases the in-flight request, so reacting to its
	// new first message would ask for the same page twice and stall.
	useEffect(() => {
		if (!reading) return;
		let current = true;
		void actions.showEarlier(conversation).then((result) => {
			if (!current) return;
			if (result.taken && result.came) {
				setPagesRead(pagesRead + 1);
				return;
			}
			setPending(false);
			setMenu(false);
			if (!result.taken) showToast(noticeText(result.notice));
		});
		return () => { current = false; };
	}, [actions, conversation, pagesRead, reading]);
	useEffect(() => {
		if (!pending || missing) return;
		setPending(false);
		if (oldest) goToMessage(conversation, oldest.seq);
	}, [conversation, goToMessage, missing, oldest, pending]);

	if (first === undefined || (!missing && (!oldest || oldest === messages[messages.length - 1]))) return null;
	const preview = oldest && questionLine(oldest);
	return (
		<div data-slot="work-open-questions" className="flex shrink-0 items-center gap-1 border-b px-3 py-1 text-xs">
			<span className="shrink-0 font-medium">{questionCountLabel(count)}</span>
			{count > 1 && (
				<DropdownMenu open={menu} onOpenChange={setMenu}>
					<DropdownMenuTrigger asChild>
						<Button type="button" variant="ghost" size="icon-xs" aria-label={t("work.questions.all")}>
							<ChevronDown />
						</Button>
					</DropdownMenuTrigger>
					<DropdownMenuContent align="start" className="w-80 max-w-[calc(100vw-1rem)]">
						{missing ? <DropdownMenuItem disabled>{t("common.loading")}</DropdownMenuItem> :
							questions.map((question) => (
								<DropdownMenuItem key={question.seq} onSelect={() => goToMessage(conversation, question.seq)}>
									<span className="min-w-0 flex-1 truncate">{questionLine(question)}</span>
									<time className="shrink-0 text-meta text-muted-foreground">
										{momentLabel(question.createdAtMs, today)}
									</time>
								</DropdownMenuItem>
							))}
					</DropdownMenuContent>
				</DropdownMenu>
			)}
			<span className="min-w-0 flex-1 truncate text-muted-foreground">{preview && `· ${preview}`}</span>
			<Button type="button" size="xs" variant="ghost" disabled={pending}
				onClick={() => oldest ? goToMessage(conversation, oldest.seq) : setPending(true)}>
				{pending ? t("common.loading") : t("work.questions.go")}
			</Button>
		</div>
	);
}
