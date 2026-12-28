import assert from "node:assert/strict";
import test from "node:test";
import { pagesToRead } from "./release-pages.mjs";

const news = "src/app/changelog.ts";

test("a release asks for the pages that did not change with What's new", () => {
  assert.deepEqual(pagesToRead([news, "src/app/bell.ts"]), ["README.md", "docs/user-guide.md", "site/"]);
  assert.deepEqual(pagesToRead([news, "README.md"]), ["docs/user-guide.md", "site/"], "one page says nothing of the other");
  assert.deepEqual(pagesToRead([news, "README.md", "docs/user-guide.md", "site/app.js"]), []);
});

test("a release with nothing new to tell asks for no page", () => {
  assert.deepEqual(pagesToRead(["src-tauri/src/main.rs"]), []);
  assert.deepEqual(pagesToRead([news, "docs/README.md", "scripts/build-site.mjs"]), ["README.md", "docs/user-guide.md", "site/"], "only the pages themselves count");
});
