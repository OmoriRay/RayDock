export function fileDropEffect(allowed: DataTransfer["effectAllowed"]): DataTransfer["dropEffect"] {
  switch (allowed) {
    case "all": case "uninitialized": case "copy": case "copyLink": case "copyMove": return "copy";
    case "link": case "linkMove": return "link";
    default: return "none";
  }
}

declare global {
  interface Window {
    chrome: { webview: { postMessageWithAdditionalObjects(message: string, files: FileList): void } };
  }
}

export type FileDropTarget = { group: string; before?: string } | { before: string };

// undefined appends at the root (Dock/settings); null rejects the drop.
export type LocateDrop = (event: DragEvent) => FileDropTarget | undefined | null;

export function drawerDropTarget(rect: Pick<DOMRect, "left" | "right" | "top" | "bottom"> | undefined,
  group: string | undefined, x: number, y: number): { group: string } | null {
  return group && rect && x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom
    ? { group } : null;
}

export function listenForFileDrops(onHover: (active: boolean) => void, onError: (error: unknown) => void, locate?: LocateDrop) {
  let leaveTimer: number | undefined;
  let active = false;
  let depth = 0;
  function highlight(next: boolean) {
    if (next === active) return;
    active = next;
    onHover(next);
  }
  function over(event: DragEvent) {
    const data = event.dataTransfer;
    if (!data?.types.includes("Files")) return;
    if (event.type === "dragenter") depth++;
    window.clearTimeout(leaveTimer);
    event.preventDefault();
    data.dropEffect = fileDropEffect(data.effectAllowed);
    if (data.dropEffect !== "none" && locate?.(event) === null) data.dropEffect = "none";
    highlight(data.dropEffect !== "none");
  }
  function leave(event: DragEvent) {
    depth = Math.max(0, depth - 1);
    if (depth && event.clientX > 0 && event.clientX < innerWidth && event.clientY > 0 && event.clientY < innerHeight) return;
    if (event.relatedTarget instanceof Node && document.contains(event.relatedTarget)) return;
    window.clearTimeout(leaveTimer);
    if (!depth && !event.relatedTarget) { highlight(false); return; }
    leaveTimer = window.setTimeout(() => { depth = 0; highlight(false); }, 55);
  }
  function drop(event: DragEvent) {
    const data = event.dataTransfer;
    window.clearTimeout(leaveTimer);
    depth = 0;
    if (!data?.files.length) {
      if (data?.types.includes("Files")) { event.preventDefault(); data.dropEffect = "none"; }
      highlight(false);
      return;
    }
    event.preventDefault();
    data.dropEffect = fileDropEffect(data.effectAllowed);
    if (data.dropEffect === "none") { highlight(false); return; }
    const target = locate?.(event);
    if (target === null) { data.dropEffect = "none"; highlight(false); return; }
    const anchor = target && "group" in target
      ? ["group", target.group, target.before].filter(Boolean).join("/") : target?.before ?? "";
    // A drop can arrive before the first dragover. Clear any final hit-test feedback too.
    active = false;
    onHover(false);
    try {
      window.chrome.webview.postMessageWithAdditionalObjects("raydock:file-drop/" + anchor, data.files);
    } catch (error) { onError(error); }
  }
  document.addEventListener("dragenter", over);
  document.addEventListener("dragover", over);
  document.addEventListener("dragleave", leave);
  document.addEventListener("drop", drop);
  return () => {
    window.clearTimeout(leaveTimer);
    document.removeEventListener("dragenter", over);
    document.removeEventListener("dragover", over);
    document.removeEventListener("dragleave", leave);
    document.removeEventListener("drop", drop);
    highlight(false);
  };
}
