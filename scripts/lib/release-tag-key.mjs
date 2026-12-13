// Takes the release tag deploy key out of this process's environment before any
// other module copies that environment for its child processes (#1598): only
// the version step's push may receive it. Import this before anything else.
export const releaseTagKey = process.env.RELEASE_TAG_KEY ?? "";
delete process.env.RELEASE_TAG_KEY;
