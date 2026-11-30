import { KeyValueList, KeyValueRow } from "@/components/common/KeyValueList";
import { Disclosure } from "@/components/ui/disclosure";
import type { EnvelopeDetailRow } from "@/lib/feedback/envelopeDetails";

/** A collapsed list of envelope fields, each value in the identifier voice.
 *  Callers build `rows` from the envelope they post (envelopeDetails.ts). */
export function FeedbackEnvelopeDetails({
	summary,
	rows,
}: {
	summary: string;
	rows: readonly EnvelopeDetailRow[];
}) {
	return (
		<Disclosure label={summary}>
			<KeyValueList labelWidth="6rem">
				{rows.map((row) => (
					<KeyValueRow key={row.label} label={row.label} mono>
						{row.value}
					</KeyValueRow>
				))}
			</KeyValueList>
		</Disclosure>
	);
}
