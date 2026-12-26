import { useCallback, useEffect, useRef, useState } from "react";
import {
	type QuickPictureOf,
	type QuickPicturePort,
	type QuickPictureRefusal,
	quickPictureFile,
} from "@/lib/quickMessage/quickMessagePicture";

/** The quick message box's picture button (#3098): one press puts a picture
 * of what the person was looking at in the draft, as a file. What a press
 * would take is asked at each showing, and again as the pointer or the keys
 * come to the button, so its name says it before the press. The system is
 * asked for its permission only by the person's own press, on the line
 * that says it will be; where no picture was taken, a line says why, until
 * the next showing. */
export function useQuickMessagePicture({
	port,
	shown,
	offered,
	to,
	attach,
	onTaking,
}: {
	/** The system's part; absent, the box takes no picture. */
	port: QuickPicturePort | undefined;
	/** Counts the times the box was shown. */
	shown: number;
	/** The one written to takes files, and so a picture. */
	offered: boolean;
	/** Whom the box writes to now. */
	to(): string | null;
	/** Puts the picture being taken in the draft the way a file being read
	 * in goes: a Send waits for it. `null`: none was taken. Over once it is
	 * in the draft, or was left out. */
	attach(taking: Promise<ReturnType<typeof quickPictureFile>[] | null>): Promise<void>;
	/** A picture is being taken, or that ended, the picture in the draft or
	 * none taken. */
	onTaking?(on: boolean): void;
}) {
	const [of, setOf] = useState<QuickPictureOf | null>(null);
	const [notice, setNotice] = useState<QuickPictureRefusal>();
	const [taking, setTaking] = useState(false);
	const [seen, setSeen] = useState(shown);
	if (seen !== shown) {
		setSeen(shown);
		setNotice(undefined);
	}
	const now = useRef({ to, attach, onTaking });
	now.current = { to, attach, onTaking };
	const busy = useRef(false);

	const asked = useRef(0);
	const askOf = useCallback(() => {
		if (!port) return;
		asked.current += 1;
		const mine = asked.current;
		// An older answer that comes after a newer one names what was in front
		// before.
		void port.target().then((next) => {
			if (mine === asked.current) setOf(next);
		});
	}, [port]);
	useEffect(() => {
		if (shown > 0 && offered) askOf();
	}, [shown, offered, askOf]);

	/** Takes the picture for the one written to now. It joins their draft,
	 * unless the person chose another meanwhile; the box takes none it was
	 * closed under. */
	const take = useCallback(async () => {
		const whom = now.current.to();
		if (!port || busy.current || whom === null) return;
		busy.current = true;
		setTaking(true);
		setNotice(undefined);
		now.current.onTaking?.(true);
		try {
			const taking = port.take();
			const attached = now.current.attach(
				taking.then((taken) => {
					if (typeof taken === "string") return null;
					return now.current.to() === whom ? [quickPictureFile(taken, new Date())] : [];
				}),
			);
			const taken = await taking;
			if (typeof taken === "string") setNotice(taken);
			await attached;
		} finally {
			busy.current = false;
			setTaking(false);
			// Told last: the picture is in the draft before the box may close.
			now.current.onTaking?.(false);
		}
	}, [port]);

	/** The person goes on from the line that says the system will ask them:
	 * it asks. Where it had allowed the picture already, the picture is
	 * taken; else the person is with the system's own window now, and the
	 * line says where they turn it on. */
	const ask = useCallback(async () => {
		if (!port) return;
		if (await port.ask()) return take();
		setNotice("notAllowed");
	}, [port, take]);

	return {
		/** What a press takes; none where there is no button. */
		of: port && offered ? of : null,
		notice: port ? notice : undefined,
		taking,
		askOf,
		take,
		ask,
		dismiss: useCallback(() => setNotice(undefined), []),
		openSettings: useCallback(() => port?.openSettings(), [port]),
	};
}
