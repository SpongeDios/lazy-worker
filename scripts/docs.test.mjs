// Keeps the written docs and the site true to the app: links that lead somewhere, controls called by the name they have
// now, and a site that says the same thing in its page and in its two languages.

import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import vm from "node:vm";

import * as messages from "../src/i18n/messages.ts";
import * as systems from "../src/i18n/systems.ts";
import { notInterface } from "./docs-words.mjs";

const root = path.resolve(import.meta.dirname, "..");
const read = file => fs.readFileSync(path.join(root, file), "utf8");
const prose = file => read(file).replace(/```[\s\S]*?```/g, "");

const documents = ["README.md", "CONTRIBUTING.md", "SECURITY.md",
  ...fs.readdirSync(path.join(root, "docs")).filter(name => name.endsWith(".md")).map(name => `docs/${name}`)];
/** The ones a person reads with the app in front. */
const guides = ["README.md", "docs/user-guide.md", "docs/install.md"];

/** The anchors that GitHub gives to the headings of `file`, and the ones it writes itself. */
function anchors(file) {
  const text = prose(file);
  const seen = new Map();
  const found = new Set([...text.matchAll(/(?:id|name)="([^"]+)"/g)].map(([, id]) => id));
  for (const [, heading] of text.matchAll(/^#+ +(.+)$/gm)) {
    const slug = heading.replace(/\[([^\]]+)\]\([^)]*\)/g, "$1").replace(/<[^>]+>|&amp;/g, "").toLowerCase()
      .replace(/[^\p{L}\p{N}\s_-]/gu, "").trim().replace(/\s/g, "-");
    const times = seen.get(slug) ?? 0;
    seen.set(slug, times + 1);
    found.add(times ? `${slug}-${times}` : slug);
  }
  return found;
}

test("every link and picture of the docs leads somewhere", () => {
  const broken = [];
  for (const file of documents) {
    const text = prose(file);
    const links = [...text.matchAll(/\]\(([^)\s]+)\)/g), ...text.matchAll(/(?:href|src|srcset)="([^"]+)"/g)].map(([, to]) => to);
    for (const link of links.filter(to => !/^(https?|mailto):/.test(to))) {
      const [target, anchor] = link.split("#");
      const to = target ? path.join(path.dirname(file), decodeURI(target)) : file;
      if (!fs.existsSync(path.join(root, to)) || (anchor && to.endsWith(".md") && !anchors(to).has(anchor))) broken.push(`${file}: ${link}`);
    }
  }
  assert.deepEqual(broken, []);
});

const plain = text => text.replace(/&amp;/g, "&").replace(/[“”]/g, "").replace(/<\w[\w ]*>/g, "x").replace(/[’‘]/g, "'").replace(/\s+/g, " ").replace(/[.…:]+$/, "").trim().toLowerCase();

/** What the app can show, in English: its strings, the native menus and windows, and the words written in its pages. */
function interfaceWords() {
  const texts = [];
  const collect = value => {
    if (typeof value === "string") texts.push(value);
    else if (value && typeof value === "object") Object.values(value).forEach(collect);
  };
  collect(messages);
  collect(systems);
  const native = ["src-tauri/src/tray.rs", "src-tauri/src/platform/linux/app_mirror/view.rs",
    ...fs.readdirSync(path.join(root, "src-tauri/native/mirror")).filter(name => name.endsWith(".swift")).map(name => `src-tauri/native/mirror/${name}`)];
  // `{}`, `\(name)`: the native code fills its strings in its own way.
  for (const file of native) for (const [, text] of read(file).matchAll(/"((?:[^"\\\n]|\\\([^)]*\))+)"/g)) texts.push(text.replace(/\\\([^)]*\)|\{\w*\}/g, "{value}"));
  for (const page of fs.readdirSync(root).filter(name => name.endsWith(".html"))) {
    for (const [, text] of read(page).matchAll(/>([^<>{}]+)</g)) texts.push(text);
  }
  const words = texts.map(plain).filter(Boolean);
  const exact = new Set(words);
  for (const word of words) {
    // A long text is known by its first sentence, and one made of parts, such as "Files · no limit", by each of them.
    if (word.includes(". ")) exact.add(word.slice(0, word.indexOf(". ")));
    for (const part of word.split(" · ")) exact.add(part);
  }
  const filled = [...exact].filter(word => /\{\w+\}/.test(word) && word.replace(/\{\w+\}|\W/g, "").length > 2)
    .map(word => new RegExp(`^${word.split(/\{\w+\}/).map(part => part.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")).join(".+?")}$`));
  const known = word => exact.has(word) || filled.some(pattern => pattern.test(word));
  return words => known(plain(words)) || plain(words).split(" · ").every(known);
}

/** The bold words of `file` that name a control. A bold that ends in a full stop or a colon opens a paragraph instead. */
const controls = file => [...prose(file).matchAll(/\*\*([^*\n]+)\*\*/g)].map(([, words]) => words).filter(words => !/[.:]$/.test(words));

test("the guides call each control by the name that the app shows", () => {
  const known = interfaceWords();
  const used = new Set();
  const unknown = [];
  for (const file of guides) {
    const allowed = new Set(notInterface[file]);
    for (const words of new Set(controls(file))) {
      if (known(words)) continue;
      for (const part of words.split(/ → | › /)) {
        if (known(part)) continue;
        if (allowed.has(part)) used.add(`${file}: ${part}`);
        else unknown.push(`${file}: ${part}`);
      }
    }
  }
  assert.deepEqual([...new Set(unknown)], [],
    "the app shows no such words. Write the name that it has now, or add them to scripts/docs-words.mjs if they are not of the app");
  const listed = Object.entries(notInterface).flatMap(([file, words]) => words.map(word => `${file}: ${word}`));
  assert.deepEqual(listed.filter(word => !used.has(word)), [], "scripts/docs-words.mjs lists words that no guide needs");
});

test("the site says the same in its page and in its two languages", () => {
  const script = read("site/app.js");
  const page = read("site/index.html");
  const start = script.indexOf("const translations = {");
  const end = script.indexOf("\n};", start) + 3;
  assert.ok(start >= 0 && end > start, "site/app.js holds the texts in `translations`");
  const { en, es } = vm.runInNewContext(`${script.slice(start, end)};translations`, {});
  assert.deepEqual(Object.keys(es).sort(), Object.keys(en).sort());

  const text = html => html.replace(/<[^>]+>/g, "").replace(/&nbsp;/g, " ").replace(/&lt;/g, "<").replace(/&gt;/g, ">")
    .replace(/&quot;/g, '"').replace(/&#39;/g, "'").replace(/&amp;/g, "&").replace(/\s+/g, " ").trim();
  const shown = [...page.matchAll(/<(\w+)([^>]*?)data-i18n="(\w+)"[^>]*>([\s\S]*?)<\/\1>/g)];
  assert.ok(shown.length > 100, "the page marks its texts with data-i18n");
  for (const [, , , key, content] of shown) assert.equal(text(content), text(en[key] ?? `no text for ${key}`), `${key} of site/index.html`);

  const rest = page + script.slice(end);
  assert.deepEqual(Object.keys(en).filter(key => !new RegExp(`["'.]${key}\\b`).test(rest)), [], "texts of site/app.js that nothing shows");
});
