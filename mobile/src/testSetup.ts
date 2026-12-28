// jsdom defaults to desktop width. Start mobile tests on a phone.
window.innerWidth = 390;

// Unit tests never reach the network. The phone's one request outside its
// paired computers, the App Store lookup (`appStore.ts`), starts with the
// app, so a test that starts the app would otherwise ask Apple. A test that
// needs an answer stubs `fetch` itself.
globalThis.fetch = () => Promise.reject(new TypeError("Unit tests do not reach the network"));
