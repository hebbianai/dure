import { useLayoutEffect, useRef } from "react";

/** The same native controls in the file window and in Work. */
export function VideoViewerBody({ src, name, onError, onPlay }: {
	src: string;
	name: string;
	onError?: () => void;
	onPlay?: () => void;
}) {
	const ref = useRef<HTMLVideoElement>(null);
	useLayoutEffect(() => {
		const video = ref.current;
		if (!video) return;
		video.src = src;
		return () => {
			// Stop playback and release the decoder before the next file takes its place.
			video.pause();
			video.removeAttribute("src");
			video.load();
		};
	}, [src]);
	return (
		<video
			ref={ref}
			aria-label={name}
			controls
			muted
			onLoadedMetadata={(event) => {
				// Start each source silent until it has loaded. Play is always
				// explicit, and later mute choices belong to the native controls.
				const video = event.currentTarget;
				video.muted = false;
				// WebKit can know the dimensions and still show a black poster.
				// Seek inside the first frame without starting playback or moving a user's seek.
				if (video.paused && !video.seeking && video.currentTime === 0 && video.duration > 0.001) {
					video.currentTime = 0.001;
				}
			}}
			playsInline
			preload="metadata"
			onError={onError}
			onPlay={onPlay}
			className="min-h-0 max-h-full max-w-full rounded-md bg-black object-contain"
		/>
	);
}
