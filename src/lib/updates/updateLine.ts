// What the two lines about Dure's own version share: "… is ready" and "… is
// installed". Only that a line is open belongs to the window. It survives a
// WebView reload, unlike a restart; what was shown comes from settings.

export function readOpenLine(key: string): string | null {
	try {
		return sessionStorage.getItem(key);
	} catch {
		return null;
	}
}

export function keepOpenLine(key: string, version: string | null): void {
	try {
		if (version) sessionStorage.setItem(key, version);
		else sessionStorage.removeItem(key);
	} catch {
		// Storage unavailable: keep the line until this page unloads.
	}
}

/** A ref that calls `shown` once the line is really on screen. */
export function whenLineShown(shown: () => void) {
	return (node: HTMLDivElement | null) => {
		if (!node) return;
		if (typeof IntersectionObserver === "undefined") return shown();
		const observer = new IntersectionObserver(([entry]) => {
			if (node.isConnected && entry.isIntersecting && document.visibilityState === "visible") shown();
		});
		observer.observe(node);
		return () => observer.disconnect();
	};
}
