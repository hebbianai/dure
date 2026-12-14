import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import { demoInvoke } from "./demo/demoInvoke";

/**
 * How the app asks Rust: every command goes through this. Demo builds answer
 * every command from `demo/` instead of Rust.
 *
 * Chosen at build time (`VITE_DURE_DEMO=1`), never at runtime: a phone that
 * could flip into pretend data while paired would be a phone whose screens
 * can lie. Vite folds the condition, so the demo never ships in a real build.
 */
export const invoke: typeof tauriInvoke =
  import.meta.env.VITE_DURE_DEMO === "1" ? demoInvoke : tauriInvoke;
