// Reviewed advice for a project folder the backend refuses as a project root.
// Only the app can accept shared access on Windows.
const PROJECT_ROOT_REFUSALS = Object.freeze({
  backend_project_root_writable_by_others:
    "Other users can write to the project folder, so Dure will not run agents in it. " +
    "Remove their write access with chmod go-w <project-folder>, then retry. " +
    "Group write is accepted only when the folder's group is your private group.",
  // Backends before the private-group rule also report write access here.
  backend_project_root_unsafe:
    "The project folder must be a directory you own, named by its real path without symbolic links, " +
    "that other users cannot write to. Fix the folder or choose another, then retry.",
});

/** Guidance for a typed project-root refusal, or undefined for any other code.
 * `otherAccount`, which only a backend on Windows sends, names an account that
 * counts. */
export function projectRootRefusal(remoteCode, otherAccount, platform = process.platform) {
  if (remoteCode === "backend_project_root_writable_by_others" && (otherAccount || platform === "win32")) {
    return {
      disposition: "terminal",
      message: otherAccount
        ? `Other accounts can change this folder, and “${otherAccount}” can sign in to this computer. ` +
          "To use the folder, choose it in Dure’s main window."
        : "To use a folder other accounts can change, choose it in Dure’s main window.",
    };
  }
  return Object.hasOwn(PROJECT_ROOT_REFUSALS, remoteCode)
    ? { disposition: "terminal", message: PROJECT_ROOT_REFUSALS[remoteCode] }
    : undefined;
}
