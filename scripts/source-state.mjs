// Knows which exact sources something was done for, so nothing runs twice for the same code: the tests of a release that
// `npm run verify` or an earlier try already passed, and the pictures of the app (`pictures.mjs`).

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

/** Where this Mac keeps what a release builds and what it knows, outside the checkout. */
export const cache = path.join(os.homedir(), "Library/Caches/lazy-worker");

/** The files that carry the version, each with the text around it and how many times it holds it. */
export const versionFiles = [
  ["package.json", version => `"version": "${version}"`, 1],
  ["package-lock.json", version => `"version": "${version}"`, 2],
  ["src-tauri/tauri.conf.json", version => `"version": "${version}"`, 1],
  ["src-tauri/Cargo.toml", version => `\nversion = "${version}"`, 1],
  ["src-tauri/Cargo.lock", version => `name = "lazy-worker"\nversion = "${version}"`, 1],
];

const git = (root, args, env) => execFileSync("git", args, {
  cwd: root, env: { ...process.env, ...env }, encoding: "utf8", maxBuffer: 256 * 1024 * 1024, stdio: ["ignore", "pipe", "pipe"],
});

/** The tree of the working folder as a commit of all of it would have it. The index of the person stays as it is. */
export function workingTree(root) {
  const folder = fs.mkdtempSync(path.join(os.tmpdir(), "lazy-worker-index-"));
  const index = path.join(folder, "index");
  try {
    const own = path.resolve(root, git(root, ["rev-parse", "--git-path", "index"]).trim());
    fs.copyFileSync(own, index);
    // Git reads again the files that changed at or after the time of its index. A copy with a later time would hide a file that
    // changed in that same moment and kept its size.
    const time = Math.floor(fs.statSync(own).mtimeMs / 1000);
    fs.utimesSync(index, time, time);
    git(root, ["add", "--all"], { GIT_INDEX_FILE: index });
    return git(root, ["write-tree"], { GIT_INDEX_FILE: index }).trim();
  } finally {
    fs.rmSync(folder, { recursive: true, force: true });
  }
}

/** A name for the content of `tree`, of the files that `counts` takes. The version does not count: a release only changes that. */
export function sourceKey(root, tree = "HEAD", counts = () => true) {
  const hash = createHash("sha256");
  const versioned = new Map(versionFiles.map(([file, text]) => [file, text]));
  const version = JSON.parse(git(root, ["show", `${tree}:package.json`])).version;
  for (const entry of git(root, ["ls-tree", "-r", "-z", tree]).split("\0").filter(Boolean)) {
    const [about, file] = entry.split("\t");
    if (!counts(file)) continue;
    const text = versioned.get(file);
    hash.update(`${file}\0${text ? git(root, ["show", `${tree}:${file}`]).replaceAll(text(version), text("")) : about}\0`);
  }
  return hash.digest("hex");
}

/** Tests say something of the compiler too: another one runs them again. */
const mark = (what, key, env) => {
  const compiler = execFileSync("rustc", ["-V"], { encoding: "utf8", env: { ...process.env, ...env } }).split(" ").slice(0, 3).join(" ");
  return path.join(cache, "passed", `${what}-${createHash("sha256").update(`${key} ${compiler}`).digest("hex")}`);
};
export const passed = (what, key, env) => fs.existsSync(mark(what, key, env));
export function remember(what, key, env) {
  const file = mark(what, key, env);
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, `${new Date().toISOString()}\n`);
}
