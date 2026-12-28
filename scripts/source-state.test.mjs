import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { sourceKey, versionFiles, workingTree } from "./source-state.mjs";

/** A small repository with the files of the version. */
function repository(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "lazy-worker-state-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const git = (...args) => execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "core.hooksPath=/dev/null", ...args], { cwd: root, encoding: "utf8" });
  const write = (file, text) => {
    fs.mkdirSync(path.dirname(path.join(root, file)), { recursive: true });
    fs.writeFileSync(path.join(root, file), text);
  };
  const setVersion = version => {
    for (const [file, text] of versionFiles) write(file, file.endsWith(".json") ? `{\n  "name": "x",\n  ${text(version)}\n}\n` : `[package]${text(version)}\n`);
  };
  git("init", "-q");
  setVersion("1.0.0");
  write("src/a.ts", "one");
  git("add", "-A");
  git("commit", "-qm", "one");
  return { root, git, write, setVersion };
}

test("the same code has the same name before and after its commit, and after the version of a release", t => {
  const { root, git, write, setVersion } = repository(t);
  const before = sourceKey(root);
  write("src/a.ts", "two");
  const changed = sourceKey(root, workingTree(root));
  assert.notEqual(changed, before);
  assert.equal(git("status", "--porcelain").trim(), "M src/a.ts", "the index of the person stays as it was");
  git("commit", "-qam", "two");
  assert.equal(sourceKey(root), changed);
  setVersion("1.0.1-beta.1");
  git("commit", "-qam", "release");
  assert.equal(sourceKey(root), changed);
});

test("a new file counts, and one that is left out does not", t => {
  const { root, write } = repository(t);
  const before = sourceKey(root);
  write("src/b.ts", "new");
  assert.notEqual(sourceKey(root, workingTree(root)), before);
  assert.equal(sourceKey(root, workingTree(root), file => file !== "src/b.ts"), sourceKey(root, "HEAD", file => file !== "src/b.ts"));
});

test("a change in the second of a commit that keeps the size of the file counts", async t => {
  const { root, git, write } = repository(t);
  // From the start of a second, so the commit and the change fall in the same one.
  await new Promise(resolve => setTimeout(resolve, 1000 - (Date.now() % 1000)));
  write("src/a.ts", "two");
  git("commit", "-qam", "two");
  const before = sourceKey(root);
  write("src/a.ts", "six");
  await new Promise(resolve => setTimeout(resolve, 1000 - (Date.now() % 1000)));
  assert.notEqual(sourceKey(root, workingTree(root)), before);
});
