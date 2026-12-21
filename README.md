Chromium evidence for Dure #2856, desktop New, implementation 3d96b96231.

These are captures of the production frontend and production Work components over canned backend responses. No agent or provider was started. They are browser evidence, not native-app evidence.

The app captures compare empty Work at ed452fea9a75 with New at 3d96b96231. The Work fixtures show an empty draft, project draft, run menu, 440 CSS-pixel layout, and account-limit refusal, each in light and dark. The setup-guide capture accompanies a passing interaction proof covering keyboard use, copying guidance, retained text, frozen submitted content, status-first recovery after reload, and the identical request on explicit retry. The proof reported no page errors.

Reproduce with `pnpm ui:capture app --before ed452fea9a750417b0a6c30ed1b2ba8db141241a`, `pnpm ui:capture work-new`, and `node scripts/qa/provider-setup-guidance.mjs` in the desktop implementation branch. Native smoke was attempted through the existing disposable-root runner but storage admission refused the cold build.
