import { useContext } from "react";
import { Button } from "@/components/ui/button";
import { useWorkStartSignIn } from "@/components/work/useWorkStartSignIn";
import { WorkSignInSide } from "@/components/work/WorkConversationArea";
import { WorkSignInPanel } from "@/components/work/WorkSignInPanel";
import type { FailedStart } from "@/lib/work/failedStart";
import { useFailedStarts } from "@/lib/work/failedStartStore";

/** Login is an explicit action, never a restored side tab or a retry of the first message. */
export function WorkStartSignIn({ start, profile, busy }: {
	start: FailedStart;
	profile: string;
	busy: boolean;
}) {
	const side = useContext(WorkSignInSide);
	const { label, open, signIn } = useWorkStartSignIn(start, profile);
	const { panel } = signIn;
	if (!side || (!label && !panel)) return null;
	return (
		<>
			<Button size="xs" variant="outline" disabled={busy || !!panel} onClick={() => { if (side.current) void open?.(); }}>
				{panel?.label ?? label}
			</Button>
			<WorkSignInPanel signIn={signIn} onSignedIn={() => useFailedStarts.getState().signedIn(start)} />
		</>
	);
}
