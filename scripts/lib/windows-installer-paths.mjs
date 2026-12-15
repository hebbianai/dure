// Which pull requests build the Windows installer by themselves (#1598).
//
// That build first needs 17 minutes of a hosted macOS runner for its inputs. In
// three days pull requests spent 2,207 runner minutes on it, and none of 108
// finished builds found a defect in a change. So only a change to what is
// particular to Windows builds it on the pull request; a scheduled run builds
// main every night, and anyone can start a build of any branch.
const WINDOWS_PATTERNS = Object.freeze([
  // Rust files that are, or contain, a module which exists only in a Windows
  // build (a test holds this to the module declarations), the Windows app's crate
  // root, and the installer's own configuration.
  /^src-tauri\/src\/(?:main|native_title_bar|ssh\/liveness)\.rs$/,
  /^crates\/hebbian-bounded-process\/src\/bin\/process_job\.rs$/,
  /(?:^|\/)(?:[^/]+_)?windows(?:_[^/]+)?\.rs$/,
  /\/windows\/.+\.rs$/,
  /^src-tauri\/(?:Cargo\.toml|tauri\.windows\.conf\.json)$/,
  /^(?:\.cargo\/config|rust-toolchain)\.toml$/,
  // The workflow, its smoke test and what prepares its inputs.
  /^\.github\/workflows\/windows-desktop\.yml$/,
  /^scripts\/qa\/windows-desktop-[^/]+$/,
  /^scripts\/(?:build-hmux-product-runtime|build-remote-git-checkout-helper|stage-hmux-runtime|stage-remote-git-checkout-helper|with-hmux-build-environment)\.sh$/,
  /^scripts\/(?:ci-prepare-pnpm|ensure-ghostty-vt-proof|remote-git-checkout-helper-artifact)\.mjs$/,
  /^hmux\/crates\/terminal-core-ghostty\//,
]);

/** Whether a pull request that changes this path builds the Windows installer itself. */
export function particularToWindows(path) {
  return WINDOWS_PATTERNS.some((pattern) => pattern.test(path));
}
