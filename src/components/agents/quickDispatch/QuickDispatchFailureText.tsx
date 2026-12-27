import { FilePath } from "@/components/common/FilePath";
import { WholeWords } from "@/components/ui/whole-words";

/** Why a start failed. A path on the last line is for the person to type or
 *  copy, so it stands there by itself. */
export function QuickDispatchFailureText({ text }: { text: string }) {
	const [, said = text, path] = /^(.*)\n(\/.+)$/s.exec(text) ?? [];
	return (
		<>
			<WholeWords text={said} />
			{path && (
				<span className="mt-1 block">
					<FilePath path={path} />
				</span>
			)}
		</>
	);
}
