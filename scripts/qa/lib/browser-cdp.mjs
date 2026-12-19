export async function openCdp(url) {
  const socket = new WebSocket(url);
  const pending = new Map();
  let identifier = 0;
  let onEvent = () => {};
  await new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      socket.close();
      reject(new Error("CDP connection timeout"));
    }, 5000);
    socket.addEventListener(
      "open",
      () => {
        clearTimeout(timer);
        resolve();
      },
      { once: true },
    );
    socket.addEventListener(
      "error",
      () => {
        clearTimeout(timer);
        reject(new Error("CDP connection failed"));
      },
      { once: true },
    );
  });
  socket.addEventListener("message", (event) => {
    const message = JSON.parse(event.data);
    if (!message.id) {
      onEvent(message);
      return;
    }
    const operation = pending.get(message.id);
    if (!operation) return;
    clearTimeout(operation.timer);
    pending.delete(message.id);
    if (message.error)
      operation.reject(new Error(JSON.stringify(message.error)));
    else operation.resolve(message.result);
  });
  function request(method, params = {}, sessionId) {
    return new Promise((resolve, reject) => {
      const id = ++identifier;
      const timer = setTimeout(() => {
        pending.delete(id);
        reject(new Error(`CDP ${method} timeout`));
      }, 5000);
      pending.set(id, { resolve, reject, timer });
      socket.send(JSON.stringify({ id, method, params, sessionId }));
    });
  }
  return {
    request,
    events(callback) {
      onEvent = callback;
    },
    close() {
      socket.close();
      for (const operation of pending.values()) {
        clearTimeout(operation.timer);
        operation.reject(new Error("CDP probe closed"));
      }
      pending.clear();
    },
  };
}
