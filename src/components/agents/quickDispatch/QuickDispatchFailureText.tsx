import { FilePath } from "@/components/common/FilePath";
import { WholeWords } from "@/components/ui/whole-words";
import { isStartFolder } from "@/lib/agents/startStepWords";

/** Why a start failed. A path on the last line is for the person to type or
 *  copy, so it stands there by itself. */
export function QuickDispatchFailureText({ text }: { text: string }) {
	const last = text.lastIndexOf("\n");
	const path = last < 0 ? "" : text.slice(last + 1);
	if (!isStartFolder(path)) return <WholeWords text={text} />;
	return (
		<>
			<WholeWords text={text.slice(0, last)} />
			<span className="mt-1 block">
				<FilePath path={path} />
			</span>
		</>
	);
}
