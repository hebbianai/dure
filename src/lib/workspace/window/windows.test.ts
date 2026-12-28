import { existsSync, readdirSync, readFileSync } from "node:fs";
import { fileURLToPath, URL } from "node:url";
import { describe, expect, it, vi } from "vitest";
import {
	DURABLE_STORE_REHYDRATED_EVENT,
  nativeShellRadius,
	rehydrateDurableStore,
  rememberedMainDesktopId,
  rememberMainDesktopId,
  SECONDARY_WINDOW_LABEL_PREFIX,
} from "@/lib/workspace/window/windows";
import { SHELL_CORNER_RADIUS } from "@/lib/workspace/window/windowShellShape";
import { durableAppStorage, useStore } from "@/store";

interface Capability {
  windows?: string[];
  permissions?: (string | { identifier: string; allow?: { path?: string }[] })[];
}

const readCapability = (file: string) =>
  JSON.parse(
    readFileSync(
      fileURLToPath(new URL(`../../../../src-tauri/capabilities/${file}`, import.meta.url)),
      "utf8",
    ),
  ) as Capability;
const capability = readCapability("default.json");

/** Whether one of a capability's window globs (`*`, `[0-9]`) takes `label`. */
const covers = (granted: Capability, label: string) =>
  (granted.windows ?? []).some((pattern) =>
    new RegExp(
      `^${pattern
        .split(/(\*|\[[^\]]*\])/)
        .map((part) =>
          part === "*" ? ".*" : part.startsWith("[") ? part : escapeRegExp(part),
        )
        .join("")}$`,
    ).test(label),
  );

/** A window whose label matches no capability gets zero core-plugin commands:
 *  no event listening (so no live terminal output), no clipboard, no dialogs.
 *  Renaming the label prefix without touching the glob silently breaks every
 *  secondary window, so the two are pinned together here. */
describe("secondary window capability", () => {
  const permissionIds = (capability.permissions ?? []).map((permission) =>
    typeof permission === "string" ? permission : permission.identifier,
  );
  const matches = (label: string) => covers(capability, label);

  it("covers the main window", () => {
    expect(matches("main")).toBe(true);
  });

  it("covers the labels the native app mints for full windows", () => {
    expect(matches(`${SECONDARY_WINDOW_LABEL_PREFIX}1751234567890-0`)).toBe(true);
  });

  it("covers stable Agent session window labels", () => {
    expect(matches(`${SECONDARY_WINDOW_LABEL_PREFIX}session-agent-1`)).toBe(true);
  });

  it("grants webview-level focus so new windows accept keyboard input", () => {
    expect(permissionIds).toContain("core:webview:allow-set-webview-focus");
  });

  it("grants the native title each secondary window sets from what it shows", () => {
    expect(permissionIds).toContain("core:window:allow-set-title");
  });

  it("grants closing a window, which a failed move to a new window does to the one it opened", () => {
    expect(permissionIds).toContain("core:window:allow-close");
  });

  it("grants the local directory context-menu actions", () => {
    expect(permissionIds).toContain("opener:default");
    expect(permissionIds).toContain("opener:allow-open-path");
    const openPath = (capability.permissions ?? []).find(
      (permission) =>
        typeof permission !== "string" && permission.identifier === "opener:allow-open-path",
    );
    expect(typeof openPath === "string" ? undefined : openPath?.allow).toContainEqual({
      path: "$HOME/**",
    });
  });
});

/** No capability grants JS window creation. Product windows open through Rust
 *  (`open_desktop_window`, `open_secondary_window`), and dev/QA harnesses use
 *  debug-only commands in `qa.rs`. The Rust tests (`full_window_tests.rs`,
 *  `capabilities_tests.rs`) check the same through the app's ACL. */
describe("window creation capability", () => {
  const capabilitiesDir = fileURLToPath(
    new URL("../../../../src-tauri/capabilities", import.meta.url),
  );

  it("is not granted by any capability file", () => {
    expect(existsSync(`${capabilitiesDir}/window-creation.json`)).toBe(false);
    const files = readdirSync(capabilitiesDir).filter((file) =>
      file.endsWith(".json"),
    );
    expect(files.length).toBeGreaterThan(0);
    for (const file of files) {
      const granted = readCapability(file);
      const ids = (granted.permissions ?? []).map((permission) =>
        typeof permission === "string" ? permission : permission.identifier,
      );
      expect(ids, file).not.toContain("core:webview:allow-create-webview-window");
    }
  });
});

describe("main desktop persistence naming", () => {
  it("writes the canonical Dure key and only reads the pre-rename key as fallback", () => {
    localStorage.clear();
    localStorage.setItem("hebbian-ide:last-main-desktop", "legacy-desktop");
    expect(rememberedMainDesktopId()).toBe("legacy-desktop");

    rememberMainDesktopId("canonical-desktop");
    expect(localStorage.getItem("dure:last-main-desktop")).toBe("canonical-desktop");
    expect(localStorage.getItem("hebbian-ide:last-main-desktop")).toBe("legacy-desktop");
    expect(rememberedMainDesktopId()).toBe("canonical-desktop");
  });
});

describe("durable store rehydration", () => {
	it("reconciles the durable adapter before hydrating Zustand", async () => {
		vi.stubGlobal("window", new EventTarget());
		const order: string[] = [];
		const reconcile = vi
			.spyOn(durableAppStorage, "reconcile")
			.mockImplementationOnce(async () => {
				order.push("reconcile");
			});
		const rehydrate = vi
			.spyOn(useStore.persist, "rehydrate")
			.mockImplementationOnce(async () => {
				order.push("hydrate");
			});
		try {
			await rehydrateDurableStore();
			expect(order).toEqual(["reconcile", "hydrate"]);
		} finally {
			reconcile.mockRestore();
			rehydrate.mockRestore();
			vi.unstubAllGlobals();
		}
	});

	it("emits the rehydrated event only after hydration succeeds", async () => {
		const failure = new Error("hydrate failed");
		vi.stubGlobal("window", new EventTarget());
		const rehydrate = vi
			.spyOn(useStore.persist, "rehydrate")
			.mockRejectedValueOnce(failure);
		const listener = vi.fn();
		window.addEventListener(DURABLE_STORE_REHYDRATED_EVENT, listener);
		try {
			await expect(rehydrateDurableStore()).rejects.toBe(failure);
			expect(listener).not.toHaveBeenCalled();

			rehydrate.mockResolvedValueOnce(undefined);
			await rehydrateDurableStore();
			expect(listener).toHaveBeenCalledOnce();
		} finally {
			window.removeEventListener(DURABLE_STORE_REHYDRATED_EVENT, listener);
			rehydrate.mockRestore();
			vi.unstubAllGlobals();
		}
	});
});

function escapeRegExp(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

interface MacWindowConfig {
  transparent?: boolean;
  acceptFirstMouse?: boolean;
  windowEffects?: { effects?: string[]; state?: string; radius?: number };
}

const macWindow = (
  JSON.parse(
    readFileSync(
      fileURLToPath(new URL("../../../../src-tauri/tauri.macos.conf.json", import.meta.url)),
      "utf8",
    ),
  ) as { app?: { windows?: MacWindowConfig[] } }
).app?.windows?.[0];

/** Main window native glass configuration in `tauri.macos.conf.json` is the
 *  single source of truth inherited by Rust-opened windows. Keep its corner
 *  radius aligned with CSS `SHELL_CORNER_RADIUS` and verify its material. */
describe("glass window native options", () => {
  it("keeps the macOS main window transparent for its effect view", () => {
    expect(macWindow?.transparent).toBe(true);
  });

  it("matches the native effect radius to the shell CSS corner radius", () => {
    expect(macWindow?.windowEffects?.radius).toBe(SHELL_CORNER_RADIUS);
  });

  it("uses active menu material for the shell glass", () => {
    expect(macWindow?.windowEffects?.effects).toEqual(["menu"]);
    expect(macWindow?.windowEffects?.state).toBe("active");
  });

  it("flattens the native corner radius to zero in fullscreen", () => {
    expect(nativeShellRadius(true)).toBe(0);
    expect(nativeShellRadius(false)).toBe(SHELL_CORNER_RADIUS);
    expect(nativeShellRadius(false, 16)).toBe(16);
    expect(nativeShellRadius(true, 16)).toBe(0);
  });

  it("delivers the first click on an inactive macOS window to the webview", () => {
    expect(macWindow?.acceptFirstMouse).toBe(true);
  });
});
