import { marked } from "marked";
import createDOMPurify from "dompurify";

// Shared GFM + DOMPurify renderer for project and version Markdown notes.
marked.setOptions({ gfm: true, breaks: true });
const mdRenderer = new marked.Renderer();
mdRenderer.link = ({ href, title, tokens }) =>
  `<a href="${href}" target="_blank" rel="noopener noreferrer"${title ? ` title="${title}"` : ""}>${tokens.map((token) => token.raw).join("")}</a>`;
marked.use({ renderer: mdRenderer });

const purify = typeof window !== "undefined" ? createDOMPurify(window) : null;

const FALLBACK_ALLOWED = new Set([
  "A",
  "B",
  "BLOCKQUOTE",
  "BR",
  "CODE",
  "DEL",
  "EM",
  "H1",
  "H2",
  "H3",
  "H4",
  "H5",
  "H6",
  "HR",
  "INPUT",
  "LI",
  "OL",
  "P",
  "PRE",
  "STRONG",
  "TABLE",
  "TBODY",
  "TD",
  "TH",
  "THEAD",
  "TR",
  "UL",
]);

const FALLBACK_FORBIDDEN = new Set([
  "SCRIPT",
  "STYLE",
  "IFRAME",
  "OBJECT",
  "EMBED",
  "LINK",
  "META",
  "BASE",
  "FORM",
  "BUTTON",
]);

function fallbackSanitize(html: string): string {
  const doc = new DOMParser().parseFromString(`<div id="__md">${html}</div>`, "text/html");
  const root = doc.getElementById("__md");
  if (!root) return "";
  const sanitizeNode = (node: Element) => {
    const tag = node.tagName;
    if (FALLBACK_FORBIDDEN.has(tag)) {
      node.remove();
      return;
    }
    if (!FALLBACK_ALLOWED.has(tag)) {
      node.replaceWith(...Array.from(node.childNodes));
      return;
    }
    for (const attr of Array.from(node.attributes)) {
      const name = attr.name.toLowerCase();
      const value = attr.value;
      const safeAttr = [
        "href",
        "target",
        "rel",
        "title",
        "class",
        "checked",
        "disabled",
        "type",
      ].includes(name);
      const safeHref = name !== "href" || /^(https?:|mailto:|#)/i.test(value);
      if (!safeAttr || !safeHref) node.removeAttribute(attr.name);
    }
    for (const child of Array.from(node.children)) sanitizeNode(child);
  };
  for (const child of Array.from(root.children)) sanitizeNode(child);
  return root.innerHTML;
}

export function renderSafeMarkdown(source: string): string {
  if (!source.trim()) {
    return '<p class="md-empty">暂无内容，切回编辑模式开始记录。</p>';
  }
  try {
    const html = marked.parse(source, { async: false }) as string;
    if (purify?.isSupported) {
      return purify.sanitize(html, { ADD_ATTR: ["target", "rel"] });
    }
    return fallbackSanitize(html);
  } catch (error) {
    console.error("[note] markdown render failed:", error);
    return `<pre>${String(error)}</pre>`;
  }
}
