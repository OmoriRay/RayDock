import test from "node:test";
import assert from "node:assert/strict";
import { scopeDockCss } from "../src/customCss.ts";

const root = '[data-ray-dock="true"]';
const scope = css => scopeDockCss(css, root);

test("omits empty styles and wraps valid CSS in a Dock scope", () => {
  assert.equal(scope(""), "");
  assert.equal(scope(" \t\n"), "");
  assert.equal(scope("  .shelf { opacity: .8; } "), "@scope (" + root + ") {\n.shelf { opacity: .8; }\n}");
});

test("removes plain, multiline, case-insensitive and escaped imports", () => {
  const css = [
    '@import "https://example.test/a.css";',
    '@ImPoRt\n  url("https://example.test/b;2.css")\n  screen and (min-width: 500px);',
    '@\\69mport "https://example.test/c.css";',
    '.shelf { color: #89dfff; }',
  ].join("\n");
  assert.equal(scope(css), scope(".shelf { color: #89dfff; }"));
  assert.equal(scope("@import/**/ url(foo.css);"), "");
  assert.equal(scope("@import 'foo.css'"), "");
});

test("preserves nesting, media queries and import-like text in strings and comments", () => {
  const css = '/* @import not-a-rule; */\n@media (min-width: 500px) { .dock-cell { &:hover { --label: "@import; }"; } } }';
  assert.equal(scope(css), "@scope (" + root + ") {\n" + css + "\n}");
});

test("rejects malformed input that could close the scope early", () => {
  assert.equal(scope("} body { display: none; } @media all {"), "");
  assert.equal(scope(".shelf { color: red"), "");
  assert.equal(scope("/*"), "");
});
