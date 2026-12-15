// 开发用：在普通浏览器里预览界面时（没有 Tauri），把命令转发给本机的 devbridge
// （`cargo run --example devbridge`，只监听 127.0.0.1:1421）。只在 vite 开发模式且不在 Tauri 里时生效。
type Callback = (payload: unknown) => void;

// 端口默认 1421，可用 VITE_DEVBRIDGE_PORT 改（后端对应 MNEMO_DEVBRIDGE_PORT）
const BRIDGE = `http://127.0.0.1:${import.meta.env.VITE_DEVBRIDGE_PORT ?? "1421"}/invoke/`;

declare global {
  interface Window {
    __TAURI_INTERNALS__?: Record<string, unknown>;
  }
}

if (import.meta.env.DEV && typeof window !== "undefined" && !window.__TAURI_INTERNALS__) {
  const callbacks = new Map<number, Callback>();
  let nextId = 1;
  const call = async (cmd: string, args: Record<string, unknown>) => {
    const res = await fetch(BRIDGE + cmd, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(args),
    });
    const data = await res.json();
    if (!res.ok) throw data;
    return data;
  };
  window.__TAURI_INTERNALS__ = {
    transformCallback(callback: Callback) {
      const id = nextId++;
      callbacks.set(id, callback);
      return id;
    },
    unregisterCallback(id: number) {
      callbacks.delete(id);
    },
    async invoke(cmd: string, args: Record<string, unknown> = {}) {
      if (cmd === "copy_text_to_clipboard") {
        await navigator.clipboard.writeText(String(args.text ?? ""));
        return true;
      }
      // 事件（如 session-index-status）在浏览器预览里收不到，订阅直接返回
      if (cmd.startsWith("plugin:event|")) return 0;
      if (cmd === "stream_session_messages") {
        const channel = args.onChunk as { id: number };
        const { onChunk: _omit, ...rest } = args;
        const chunks: unknown[] = await call(cmd, rest);
        const deliver = callbacks.get(channel.id);
        chunks.forEach((message, index) => deliver?.({ index, message }));
        deliver?.({ index: chunks.length, end: true });
        return null;
      }
      return call(cmd, args);
    },
  };
  // 取消订阅时 @tauri-apps/api/event 会调这里；浏览器预览没有事件，什么也不做
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
  console.info(`[mnemo] 浏览器预览模式：命令转发到 devbridge (${BRIDGE})`);
}

export {};
