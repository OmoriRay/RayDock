import { Channel } from "@tauri-apps/api/core";
import { errorText, send } from "./model";

// Each webview has its own module instance. Register before the UI can accept input.
const writes = new Set<Promise<unknown>>();
export function trackWrite<T>(write: Promise<T>): Promise<T> {
  writes.add(write);
  return write.finally(() => writes.delete(write));
}

export function commitFocusedInput() {
  if (document.activeElement instanceof HTMLInputElement) document.activeElement.blur();
}

export const windowFlush: { settings?: () => Promise<void> } = {};

export async function registerWindowFlush() {
  const channel = new Channel<number | null>();
  channel.onmessage = async request => {
    if (request === null) {
      document.body.inert = false;
      return;
    }
    let error: string | null = null;
    try {
      commitFocusedInput();
      document.body.inert = true;
      const inflight = [...writes];
      await Promise.all([...inflight, windowFlush.settings?.()]);
      while (writes.size) await Promise.all(writes);
    } catch (cause) {
      error = errorText(cause);
    }
    await send("finish_flush", { request, error });
  };
  await send("register_flush", { channel });
}
