import { useEffect } from "react";
import { ActivityDot } from "@/components/agents/StatusBits";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { useWorkStartQueueStore } from "@/lib/work/workStartQueueStore";
import { WorkAppWrite } from "@/components/work/WorkAppWrite";
import { useStoreAgent } from "@/components/work/useWorkAgentSteps";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { appWriteFor } from "@/lib/agents/appWrites";
import { t } from "@/lib/i18n";
import type { AppWriteRequest } from "@/lib/ipc/appWrites";

function RequestCard({ request, stack }: { request: AppWriteRequest; stack: string[] }) {
	const agent = useStoreAgent(request.agentId);
	const requester = agent && appWriteFor(agent, request) ? agent : undefined;
	return <WorkAppWrite request={request} requester={requester}
		agentName={requester?.displayName || requester?.name || request.agentId} stack={stack} />;
}

/** Always reachable, even without a conversation or a matching search result. */
export function WorkAppRequests() {
	const requests = useAgentAttention(state => state.appWrites);
	const opened = useWorkConversationStore(state => state.appRequests);
	const waiting = requests.filter(request => request.status === "waiting");
	const selected = opened.length > 0;
	if (!waiting.length) return null;
	const select = () => {
		useWorkNewStore.getState().close();
		useWorkStartQueueStore.getState().clearSelection();
		if (!selected) useWorkConversationStore.getState().showAppRequests(waiting.map(request => request.id));
	};
	return (
		<Button type="button" variant="ghost" size="sm" aria-current={selected || undefined}
			aria-label={`${t("work.appWrite.requests")} ${waiting.length}`}
			className={cn("mx-1.5 shrink-0 justify-start gap-2 text-xs", selected && "bg-glass-tint-selected text-foreground")}
			onClick={select}>
			<ActivityDot activity="blocked" decorative />
			{t("work.appWrite.requests")}
			<span className="ml-auto shrink-0 tabular-nums text-muted-foreground">{waiting.length}</span>
		</Button>
	);
}

export function WorkAppRequestColumn() {
	const requests = useAgentAttention(state => state.appWrites);
	const opened = useWorkConversationStore(state => state.appRequests);
	useEffect(() => {
		if (!opened.length) return;
		const waiting = requests.filter(request => request.status === "waiting");
		const selection = useWorkConversationStore.getState();
		// The desktop keeps the sending card and its outcome for the same
		// interval as the conversation. Only the list count ends on press.
		if (!waiting.length && !requests.some(request => opened.includes(request.id))) selection.leaveAppRequests();
		else if (waiting.some(request => !opened.includes(request.id))) {
			selection.showAppRequests(requests.filter(request => request.status === "waiting" || opened.includes(request.id)).map(request => request.id));
		}
	}, [requests, opened]);
	const cards = requests.filter(request => opened.includes(request.id) || request.status === "waiting");
	const stack = cards.map(request => `${request.id}:${request.status}`);
	return (
		<section aria-label={t("work.appWrite.requests")} className="flex min-h-0 min-w-0 flex-1 flex-col">
			<header className="flex h-10 shrink-0 items-center border-b border-glass-hairline px-4">
				<h1 className="m-0 text-xs font-medium">{t("work.appWrite.requests")}</h1>
			</header>
			<div className="min-h-0 flex-1 overflow-y-auto p-3">
				<div className="mx-auto flex max-w-2xl flex-col gap-3">
					{cards.map(request => <RequestCard key={request.id} request={request} stack={stack} />)}
				</div>
			</div>
		</section>
	);
}
