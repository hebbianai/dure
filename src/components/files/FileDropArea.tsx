import {
	type CSSProperties,
	createContext,
	type ReactNode,
	type RefObject,
	useContext,
	useEffect,
	useRef,
	useState,
} from "react";
import { isExternalFileDrag } from "@/lib/files/externalFileDrop";
import { cn } from "@/lib/utils";

type TakeFiles = (files: readonly File[]) => void;

const Area = createContext<RefObject<TakeFiles | null> | null>(null);

/** An area, such as an open conversation, whose files dropped anywhere go to
 * the prompt box inside it (`useAreaFileDrops`), as a drop on the box's field
 * would. A drop on the field itself is the field's (broughtFiles) and passes
 * by. Never the window, which would open one in place of the app. While files
 * are dragged over it, it wears the app's drop-target look: the hover tint
 * under a ring/30 hairline, as a pane a pane is dragged over. */
export function FileDropArea({
	className,
	style,
	children,
}: {
	className?: string;
	style?: CSSProperties;
	children: ReactNode;
}) {
	const box = useRef<TakeFiles | null>(null);
	// Entered and not left yet: each element the drag crosses enters before
	// the one it leaves, so the count stays above zero inside.
	const depth = useRef(0);
	const [over, setOver] = useState(false);
	const leave = () => {
		depth.current = 0;
		setOver(false);
	};
	return (
		<div
			data-dropping={over || undefined}
			className={cn(className, over && "bg-glass-tint-hover inset-ring-1 inset-ring-ring/30")}
			style={style}
			onDragEnter={(event) => {
				if (!box.current || !isExternalFileDrag(event.dataTransfer)) return;
				depth.current += 1;
				setOver(true);
			}}
			onDragOver={(event) => {
				if (!box.current || !isExternalFileDrag(event.dataTransfer)) return;
				event.preventDefault();
				event.dataTransfer.dropEffect = "copy";
			}}
			onDragLeave={() => {
				if (depth.current === 0) return;
				depth.current -= 1;
				if (depth.current === 0) setOver(false);
			}}
			onDrop={(event) => {
				leave();
				const take = box.current;
				if (event.defaultPrevented || !take || !isExternalFileDrag(event.dataTransfer)) return;
				event.preventDefault();
				take([...event.dataTransfer.files]);
			}}
		>
			<Area.Provider value={box}>{children}</Area.Provider>
		</div>
	);
}

/** Makes `onFiles` the area's prompt box while it is given: what is dropped
 * anywhere on the area goes there. Outside an area it does nothing. */
export function useAreaFileDrops(onFiles: TakeFiles | undefined): void {
	const box = useContext(Area);
	const latest = useRef(onFiles);
	latest.current = onFiles;
	const given = onFiles !== undefined;
	useEffect(() => {
		if (!box || !given) return;
		const take: TakeFiles = (files) => latest.current?.(files);
		box.current = take;
		return () => {
			if (box.current === take) box.current = null;
		};
	}, [box, given]);
}
