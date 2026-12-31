import { useState } from "react";
import { ActivityDot } from "@/components/agents/StatusBits";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogHeader, DialogTitle } from "@/components/ui/dialog";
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

/** Always reachable, even without a conversation. Keep the open set still
 * under the person's pointer while the desktop supplies decisions and results. */
export function WorkAppRequests() {
	const requests = useAgentAttention(state => state.appWrites);
	const [opened, setOpened] = useState<readonly string[]>([]);
	const waiting = requests.filter(request => request.status === "waiting");
	const cards = requests.filter(request => opened.includes(request.id));
	if (!waiting.length && !cards.length) return null;
	const stack = cards.map(request => `${request.id}:${request.status}`);
	return (
		<>
			{waiting.length > 0 && (
				<Button type="button" variant="ghost" size="sm" className="mx-1.5 justify-start gap-2 text-xs"
					onClick={() => setOpened(waiting.map(request => request.id))}>
					<ActivityDot activity="blocked" decorative />
					{t("work.appWrite.requests")}
					<span className="ml-auto tabular-nums text-muted-foreground">{waiting.length}</span>
				</Button>
			)}
			<Dialog open={cards.length > 0} onOpenChange={open => { if (!open) setOpened([]); }}>
				<DialogContent aria-describedby={undefined} className="max-h-[85vh] overflow-y-auto">
					<DialogHeader><DialogTitle>{t("work.appWrite.requests")}</DialogTitle></DialogHeader>
					{cards.map(request => <RequestCard key={request.id} request={request} stack={stack} />)}
				</DialogContent>
			</Dialog>
		</>
	);
}
