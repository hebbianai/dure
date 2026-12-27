import type { DesktopPlatform } from "@/lib/workspace/desktop/desktopPlatform";

export type FileTreeContextAction =
  | "open-directory-window"
  | "reveal"
  | "share"
  | "delete-permanently";

export function fileTreeContextActions(input: {
  source: "local" | "ssh";
  isDirectory: boolean;
  platform: DesktopPlatform;
}): FileTreeContextAction[] {
  if (input.source === "ssh") return ["delete-permanently"];
  return [
    ...(input.isDirectory ? (["open-directory-window"] as const) : []),
    // In Finder, Explorer or its folder, as the platform has it.
    "reveal",
    // The share sheet is macOS's; elsewhere the command refuses.
    ...(input.platform === "macos" ? (["share"] as const) : []),
  ];
}
