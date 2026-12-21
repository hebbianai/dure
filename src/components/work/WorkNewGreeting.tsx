import { type CSSProperties, useEffect, useState } from "react";
import { useDocumentVisible } from "@/components/common/useDocumentVisible";
import { t } from "@/lib/i18n";
import { dureMarkSvgDataUrl } from "@/lib/ui/dureMark";
import {
	type LogoDot,
	sampleDotField,
} from "@/lib/workspace/boot/logoDotField";
import "./work-new-greeting.css";

const SIZE = 360;

/** The same mark and dot sampler as the boot screen, at a quieter scale. */
export function WorkNewGreeting() {
	const [dots, setDots] = useState<readonly LogoDot[]>([]);
	const visible = useDocumentVisible();
	useEffect(() => {
		const image = document.createElement("img");
		image.onload = () => {
			const canvas = document.createElement("canvas");
			canvas.width = canvas.height = SIZE;
			const context = canvas.getContext("2d");
			if (!context) return;
			context.drawImage(image, 0, 0, SIZE, SIZE);
			const pixels = context.getImageData(0, 0, SIZE, SIZE).data;
			setDots(
				sampleDotField(
					(x, y) => pixels[((y | 0) * SIZE + (x | 0)) * 4 + 3] / 255,
					SIZE,
					9,
				),
			);
		};
		image.src = dureMarkSvgDataUrl(SIZE);
		return () => {
			image.onload = null;
		};
	}, []);
	return (
		<div
			className="work-new-greeting"
			data-slot="work-new-greeting"
			data-paused={!visible}
		>
			<div className="work-new-greeting-content">
				<svg
					viewBox={`-36 -36 ${SIZE + 72} ${SIZE + 72}`}
					aria-hidden="true"
					className="work-new-greeting-mark"
				>
					<g>
						{dots.map((dot) => (
							<circle
								key={`${dot.x}:${dot.y}`}
								cx={dot.x}
								cy={dot.y}
								r={2.5}
								fill="currentColor"
								style={
									{
										"--dot-x": `${Math.cos(dot.phase) * 38}px`,
										"--dot-y": `${Math.sin(dot.phase) * 38}px`,
										"--dot-delay": `${dot.base * 240}ms`,
										"--dot-opacity": dot.base * 0.65,
									} as CSSProperties
								}
							/>
						))}
					</g>
				</svg>
				<p className="m-0 px-4 text-center text-lg text-muted-foreground">
					{t("work.new.greeting")}
				</p>
			</div>
		</div>
	);
}
