import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { prepareCopy, takeVersionCommit } from "./release-copy.mjs";

function checkoutAndCopy(t) {
  const folder = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "lazy-worker-copy-")));
  t.after(() => fs.rmSync(folder, { recursive: true, force: true }));
  const [checkout, copy] = [path.join(folder, "checkout"), path.join(folder, "cache/copy")];
  fs.mkdirSync(checkout);
  const git = (cwd, ...args) => execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "core.hooksPath=/dev/null", ...args], { cwd, encoding: "utf8" }).trim();
  const commit = (cwd, file, text) => {
    fs.writeFileSync(path.join(cwd, file), text);
    git(cwd, "add", file);
    git(cwd, "commit", "-qm", file);
    return git(cwd, "rev-parse", "HEAD");
  };
  git(checkout, "init", "-q", "-b", "main");
  commit(checkout, "package.json", "1");
  return { checkout, copy, git, commit };
}

test("the copy holds the last commit, and the checkout keeps its changes when it takes the version", t => {
  const { checkout, copy, git, commit } = checkoutAndCopy(t);
  fs.writeFileSync(path.join(checkout, "work.txt"), "not ready");
  prepareCopy(checkout, copy);
  assert.equal(fs.existsSync(path.join(copy, "work.txt")), false);
  const version = commit(copy, "package.json", "2");
  takeVersionCommit({ root: copy, checkout });
  assert.equal(git(checkout, "rev-parse", "main"), version);
  assert.equal(git(checkout, "rev-parse", "--abbrev-ref", "HEAD"), "main");
  assert.equal(fs.readFileSync(path.join(checkout, "work.txt"), "utf8"), "not ready");
});

test("a copy that a stopped release left is brought to the last commit", t => {
  const { checkout, copy, git, commit } = checkoutAndCopy(t);
  prepareCopy(checkout, copy);
  fs.writeFileSync(path.join(copy, "package.json"), "half");
  const last = commit(checkout, "fix.txt", "fixed");
  prepareCopy(checkout, copy);
  assert.equal(git(copy, "rev-parse", "HEAD"), last);
  assert.equal(git(copy, "status", "--porcelain"), "");
});

test("a commit made meanwhile stops the release before it builds", t => {
  const { checkout, copy, git, commit } = checkoutAndCopy(t);
  prepareCopy(checkout, copy);
  commit(copy, "package.json", "2");
  const mine = commit(checkout, "other.txt", "x");
  assert.throws(() => takeVersionCommit({ root: copy, checkout }), /could not take the version commit/);
  assert.equal(git(checkout, "rev-parse", "HEAD"), mine);
});
