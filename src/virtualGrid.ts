export const ICON_TILE_MIN_WIDTH = 84;
export const ICON_TILE_HEIGHT = 86;
export const ICON_GRID_GAP = 8;

export function iconFileStem(relativeName: string): string {
  const file = relativeName.slice(Math.max(relativeName.lastIndexOf("/"), relativeName.lastIndexOf("\\")) + 1);
  const dot = file.lastIndexOf(".");
  return dot > 0 ? file.slice(0, dot) : file;
}

export function iconFolderPath(relativeName: string): string {
  const normalized = relativeName.replaceAll("\\", "/");
  const slash = normalized.lastIndexOf("/");
  return slash > 0 ? normalized.slice(0, slash) : "";
}

function matchesFolderSegments(folderPath: string, segments: readonly string[]): boolean {
  if (!folderPath) return false;
  const parts = folderPath.toLowerCase().split("/");
  let cursor = 0;
  for (const segment of segments) {
    let found = -1;
    for (let i = cursor; i < parts.length; i++) {
      if (parts[i].includes(segment)) {
        found = i;
        break;
      }
    }
    if (found < 0) return false;
    cursor = found + 1;
  }
  return true;
}

const shortLatinWord = /^[a-z]{1,2}$/;

function isAsciiLetter(code: number): boolean {
  return code >= 97 && code <= 122;
}

function matchRank(stem: string, term: string, strictShort: boolean): number {
  if (stem === term) return 0;
  let best = 99;
  let from = 0;
  while (from <= stem.length - term.length) {
    const idx = stem.indexOf(term, from);
    if (idx < 0) break;
    const end = idx + term.length;
    const leftLetter = idx > 0 && isAsciiLetter(stem.charCodeAt(idx - 1));
    const rightLetter = end < stem.length && isAsciiLetter(stem.charCodeAt(end));
    if (!leftLetter && !rightLetter) {
      return 1;
    }
    if (strictShort) {
      if (!rightLetter && best > 2) best = 2;
    } else if (!leftLetter) {
      if (best > 2) best = 2;
    } else if (best > 3) {
      best = 3;
    }
    from = idx + 1;
  }
  return best;
}

export function filterLibraryIcons<T extends { name: string }>(icons: readonly T[], query: string): T[] {
  const trimmed = query.trim().toLowerCase();
  if (!trimmed) return icons as T[];

  let pool: readonly T[] = icons;
  let nameTerm = trimmed;

  if (trimmed.startsWith("\\") || trimmed.startsWith("/")) {
    const rest = trimmed.replace(/^[\\/]+/, "");
    if (!rest) return icons as T[];
    const space = rest.search(/\s+/);
    const folderRaw = (space >= 0 ? rest.slice(0, space) : rest).replaceAll("\\", "/");
    nameTerm = space >= 0 ? rest.slice(space).trim() : "";
    const segments = folderRaw.split("/").filter(Boolean);
    if (segments.length > 0) {
      pool = icons.filter(icon => matchesFolderSegments(iconFolderPath(icon.name), segments));
    }
    if (!nameTerm) return pool as T[];
  }

  const strictShort = shortLatinWord.test(nameTerm);
  const buckets: T[][] = [[], [], [], []];
  for (const icon of pool) {
    const rank = matchRank(iconFileStem(icon.name).toLowerCase(), nameTerm, strictShort);
    if (rank < buckets.length) buckets[rank].push(icon);
  }
  return buckets.flat();
}

export function gridColumns(width: number, minTile = ICON_TILE_MIN_WIDTH, gap = ICON_GRID_GAP): number {
  if (!Number.isFinite(width) || width <= 0) return 1;
  return Math.max(1, Math.floor((width + gap) / (minTile + gap)));
}

export type VirtualWindow = {
  totalHeight: number;
  startIndex: number;
  endIndex: number;
  offsetY: number;
};

export function virtualWindow({
  total,
  columns,
  rowHeight = ICON_TILE_HEIGHT,
  gap = ICON_GRID_GAP,
  scrollTop,
  viewportHeight,
  overscanRows = 4,
}: {
  total: number;
  columns: number;
  rowHeight?: number;
  gap?: number;
  scrollTop: number;
  viewportHeight: number;
  overscanRows?: number;
}): VirtualWindow {
  if (total <= 0 || columns <= 0) {
    return { totalHeight: 0, startIndex: 0, endIndex: 0, offsetY: 0 };
  }
  const rows = Math.ceil(total / columns);
  const pitch = rowHeight + gap;
  const totalHeight = rows * rowHeight + Math.max(0, rows - 1) * gap;
  const maxScroll = Math.max(0, totalHeight - Math.max(viewportHeight, 0));
  const clampedTop = Math.min(Math.max(0, scrollTop), maxScroll);
  const firstVisible = Math.floor(clampedTop / pitch);
  const lastVisible = Math.floor((clampedTop + Math.max(viewportHeight, pitch)) / pitch);
  const startRow = Math.max(0, firstVisible - overscanRows);
  const endRow = Math.min(rows, lastVisible + overscanRows + 1);
  return {
    totalHeight,
    startIndex: startRow * columns,
    endIndex: Math.min(total, endRow * columns),
    offsetY: startRow * pitch,
  };
}
