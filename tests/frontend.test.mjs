import assert from "node:assert/strict";
import { after, test } from "node:test";
import { JSDOM } from "jsdom";
import { createServer } from "vite";

const dom = new JSDOM();
globalThis.window = dom.window;
const vite = await createServer({
  configFile: false,
  server: { middlewareMode: true, hmr: false, watch: null },
  optimizeDeps: { noDiscovery: true },
});
after(async () => {
  await vite.close();
  window.close();
});
const { renderMarkdown } = await vite.ssrLoadModule("/src/markdown.ts");
const { filterCommands } = await vite.ssrLoadModule("/src/command-palette.ts");
const { providerNeedsKey } = await vite.ssrLoadModule("/src/config.ts");

function render(source) {
  const body = window.document.body;
  body.innerHTML = renderMarkdown(source);
  return body;
}

test("raw HTML cannot introduce desktop commands or remote resources", () => {
  const body = render('<button data-action="approve">Click</button>\n\n<img src="https://example.org/">\n\n<style>body{display:none}</style>');
  assert.equal(body.querySelector("[data-action], img, style, button"), null);
  assert.match(body.textContent, /Click/);
});

test("Markdown images require explicit navigation and unsafe links stay inert", () => {
  const body = render("![preview](https://example.org/image) [bad](javascript:alert) ![bad](file:///private)");
  assert.equal(body.querySelector("img"), null);
  assert.deepEqual([...body.querySelectorAll('a[data-action="open-link"]')].map(a => a.getAttribute("href")),
    ["https://example.org/image", "#", "#"]);
});

test("highlighted code retains literal text and a functional copy button", () => {
  const body = render('```js\nconst x = "<img>";\n```');
  assert.equal(body.querySelector("code").textContent, 'const x = "<img>";');
  assert.ok(body.querySelector("code span"));
  assert.ok(body.querySelector('button[data-action="copy-code"]'));
  assert.equal(body.querySelector("img"), null);
});

test("large code fences skip expensive highlighting while preserving content", () => {
  const code = "const n = 1;".repeat(6000);
  const body = render("```js\n" + code + "\n```");
  assert.equal(body.querySelector("code").textContent, code);
  assert.equal(body.querySelector("code span"), null);
});

test("local provider detection uses the hostname", () => {
  assert.equal(providerNeedsKey("custom", "http://0.0.0.0"), true);
  assert.equal(providerNeedsKey("custom", "http://[::1]:1234/v1"), false);
  assert.equal(providerNeedsKey("custom", "https://localhost.example.org/v1"), true);
  assert.equal(providerNeedsKey("custom", "https://localhost@example.org/v1"), true);
});

test("palette ranks contiguous matches before scattered ones", () => {
  const items = [{ title: "New chat" }, { title: "NC" }, { title: "Settings" }];
  assert.deepEqual(filterCommands(items, " nc "), [items[1], items[0]]);
});
