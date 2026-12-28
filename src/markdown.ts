import { marked } from "marked";
import hljs from "highlight.js/lib/common";
import DOMPurify from "dompurify";
import { escapeHtml } from "./config";

marked.use({
  gfm: true,
  breaks: true,
  renderer: {
    // Document-level event handlers interpret data attributes as commands.
    // Only our own renderers may create clickable elements in a response.
    html({ text }) {
      return escapeHtml(text);
    },
    code({ text, lang }) {
      const rawLang = (lang || "").trim().split(/\s+/)[0] || "";
      const language = rawLang && hljs.getLanguage(rawLang) ? rawLang : "plaintext";
      const highlighted =
        language === "plaintext" || text.length > 64 * 1024
          ? escapeHtml(text)
          : hljs.highlight(text, { language }).value;
      const label = rawLang || "text";
      return `<div class="code-block"><div class="code-head"><span>${escapeHtml(label)}</span><button type="button" class="code-copy" data-action="copy-code">Copy</button></div><pre><code class="hljs language-${language}">${highlighted}</code></pre></div>`;
    },
    link({ href, title, tokens }) {
      const text = this.parser.parseInline(tokens);
      const safe = href && /^https?:\/\//i.test(href) ? href : "#";
      const titleAttr = title ? ` title="${escapeHtml(title)}"` : "";
      return `<a href="${escapeHtml(safe)}" data-action="open-link"${titleAttr}>${text}</a>`;
    },
    image({ href, title, text }) {
      // Remote images are rendered as links so markdown cannot silently fetch
      // arbitrary third-party resources inside the desktop shell.
      const label = text || href || "image";
      const titleAttr = title ? ` title="${escapeHtml(title)}"` : "";
      return `<a href="${escapeHtml(/^https?:\/\//i.test(href) ? href : "#")}" data-action="open-link"${titleAttr}>${escapeHtml(label)}</a>`;
    },
  },
});

DOMPurify.addHook("afterSanitizeAttributes", (node) => {
  if (node.tagName === "A") {
    node.setAttribute("rel", "noopener noreferrer");
  }
});

export function renderMarkdown(source: string): string {
  const parsed = marked.parse(source, { async: false }) as string;
  return DOMPurify.sanitize(parsed, {
    ALLOWED_TAGS: [
      "a", "blockquote", "br", "button", "code", "del", "div", "em",
      "h1", "h2", "h3", "h4", "h5", "h6", "hr", "input", "li", "ol",
      "p", "pre", "span", "strong", "table", "tbody", "td", "th", "thead", "tr", "ul",
    ],
    ALLOWED_ATTR: ["align", "checked", "class", "data-action", "disabled", "href", "start", "title", "type"],
    ALLOW_DATA_ATTR: false,
  });
}
