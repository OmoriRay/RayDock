export const customCssLimit = 65_536;

export function scopeCustomCss(value: string) {
  const scoped = scopeDockCss(value, '[data-ray-dock="true"]');
  if (!scoped) return "";
  // Let the browser reject bad tokens that change how the generated scope parses.
  try {
    new CSSStyleSheet().insertRule(scoped);
    return scoped;
  } catch (error) {
    if (error instanceof DOMException && error.name === "SyntaxError") return "";
    throw error;
  }
}

// Match CSS escapes, including the optional whitespace after a hex escape.
const name = /(?:[\w\u0080-\uffff-]|\\(?:[0-9a-f]{1,6}[ \t\n]?|[^\n]))+/iy;
const escape = /\\(?:[0-9a-f]{1,6}[ \t\n]?|[\s\S])/iy;
const quoted = /"(?:[^"\\\n]|\\[\s\S])*"|'(?:[^'\\\n]|\\[\s\S])*'/y;

export function scopeDockCss(rawCss: string, scopeSelector: string): string {
  const css = rawCss.replace(/\r\n?|\f/g, "\n").trim();
  const blocks: string[] = [];
  const parts: string[] = [];
  let start = 0;
  let importDepth: number | undefined;

  for (let i = 0; i < css.length;) {
    const char = css[i];
    if (css.startsWith("/*", i)) {
      const end = css.indexOf("*/", i + 2);
      if (end < 0) return "";
      i = end + 2;
      continue;
    }
    if (char === "'" || char === '"' || char === "\\") {
      const token = char === "\\" ? escape : quoted;
      token.lastIndex = i;
      if (!token.exec(css)) return "";
      i = token.lastIndex;
      continue;
    }
    if (char === "@" && importDepth === undefined) {
      name.lastIndex = i + 1;
      const keyword = name.exec(css)?.[0].replace(/\\(?:([0-9a-f]{1,6})[ \t\n]?|([^\n]))/gi,
        (_, hex: string | undefined, literal: string | undefined) => {
          const code = hex ? parseInt(hex, 16) : 0;
          return literal ?? (code > 0 && code <= 0x10ffff ? String.fromCodePoint(code) : "\ufffd");
        });
      if (keyword?.toLowerCase() === "import") {
        parts.push(css.slice(start, i));
        importDepth = blocks.length;
        i = name.lastIndex;
        continue;
      }
    }
    if (blocks.length === importDepth && (char === ";" || char === "}")) {
      start = char === ";" ? i + 1 : i;
      importDepth = undefined;
    }
    if (char === "{" || char === "(" || char === "[") blocks.push(char);
    // A stray closing delimiter could terminate the generated scope.
    if (char === "}" && blocks.pop() !== "{" || char === ")" && blocks.pop() !== "("
      || char === "]" && blocks.pop() !== "[") return "";
    i += 1;
  }

  if (blocks.length) return "";
  if (importDepth === undefined) parts.push(css.slice(start));
  const rules = parts.join("\n").trim();
  return rules ? "@scope (" + scopeSelector + ") {\n" + rules + "\n}" : "";
}
