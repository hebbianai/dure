import { CodexSignInNote } from "@/components/agents/CodexSignInNote";
import { Button } from "@/components/ui/button";
import { useWorkStartSignIn } from "@/components/work/useWorkStartSignIn";
import type { FailedStart } from "@/lib/work/failedStart";

/** Login is an explicit action, never a restored side tab or a retry of the first message. */
export function WorkStartSignIn({ start, profile, busy }: {
	start: FailedStart;
	profile: string;
	busy: boolean;
}) {
	const signIn = useWorkStartSignIn(start, profile);
	if (!signIn) return null;
	return (
		<>
			<Button size="xs" variant="outline" disabled={busy} onClick={() => void signIn.open()}>
				{signIn.label}
			</Button>
			<CodexSignInNote home={signIn.codexHome} />
		</>
	);
}
