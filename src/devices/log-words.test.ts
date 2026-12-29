import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { messages } from "../i18n/messages.ts";

// The Log of this device shows each event by its name, `remoteLogEvent<Name>`. A name without words shows as code, so
// what the app writes there is read from its source.
const rust = "src-tauri/src";
const wordsOf = (name: string): string => `remoteLogEvent${name.charAt(0).toUpperCase()}${name.slice(1)}`;
const without = (names: Iterable<string>): string[] =>
  [...new Set(names)].filter(name => !(wordsOf(name) in messages.en) || !(wordsOf(name) in messages.es)).sort();

function sources(folder: string): string[] {
  return readdirSync(folder, { withFileTypes: true }).flatMap(entry => {
    const path = join(folder, entry.name);
    if (entry.isDirectory()) return entry.name === "tests" ? [] : sources(path);
    return entry.name.endsWith(".rs") && entry.name !== "tests.rs" ? [path] : [];
  });
}
/** A file without its tests, which log samples, and without its comments. */
const code = (path: string): string => readFileSync(path, "utf8").split(/#\[cfg\((?:all\()?test\b[^\n]*\n(?:\s*#\[[^\n]*\n)*\s*(?:pub(?:\([a-z]+\))? )?mod /)[0].replace(/^\s*\/\/.*$/gm, "");

test("every event that the app writes to the log has words in both languages", () => {
  const log = code(join(rust, "remote/log.rs"));
  const listed = ["SECURITY", "COUNTED_SECURITY", "ACTIVITY"].flatMap(list => {
    const body = new RegExp(`const ${list}: &\\[&str\\] = &\\[([^\\]]*)\\]`).exec(log)?.[1];
    assert.ok(body, `${list} is a list of log.rs`);
    return [...body.matchAll(/"(\w+)"/g)].map(match => match[1]);
  });
  // The name is the third thing of an entry: the device, its name, the event, and what came of it.
  const written = sources(rust).flatMap(path =>
    [...code(path).matchAll(/Entry::new\(\s*(?:[^,()]|\([^()]*\))+,\s*(?:[^,()]|\([^()]*\))+,\s*"(\w+)"/g)].map(match => match[1]));
  assert.ok(listed.length > 40 && written.includes("pairBack") && written.includes("acceptPairBack"), "the events were found");
  assert.deepEqual(without([...listed, ...written]), []);
});

test("every request that a paired device may send has words, because the log names it", () => {
  const policy = code(join(rust, "dispatch/policy.rs"));
  const start = policy.indexOf("fn access(");
  const access = policy.slice(start, policy.indexOf("\n    }\n", start));
  const arms = [...access.matchAll(/((?:Self::\w+(?:\s*\{[^}]*\})?\s*\|?\s*)+)(?:if [^=]*)?=>\s*(\{[^}]*\}|[^\n]*)/g)];
  const allowed = arms.filter(([, , answer]) => !/^\{?\s*Access::LocalOnly,?\s*\}?$/.test(answer.trim()))
    .flatMap(([, names]) => [...names.matchAll(/Self::(\w+)/g)].map(match => match[1]));
  assert.ok(allowed.length > 60 && allowed.includes("MailboxPut") && allowed.includes("LeaveDevice"), "the requests were found");
  assert.deepEqual(without(allowed), []);
});
