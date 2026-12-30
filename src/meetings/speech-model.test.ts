import assert from "node:assert/strict";
import { test } from "node:test";
import { modelChanges, speechModelName } from "./speech-model";

test("a model is named for the person, and an unknown one by its id", () => {
  assert.equal(speechModelName("tinyasr-en-es-it-pt"), "TinyASR");
  assert.equal(speechModelName("whisper-large-v3-turbo"), "Large v3 Turbo");
  assert.equal(speechModelName("parakeet-tdt-0.6b-v3"), "Parakeet v3");
  assert.equal(speechModelName("cohere-nano"), "Cohere Nano");
  assert.equal(speechModelName("future-model"), "future-model");
});

test("only the line where the model changes is marked, and a line with no model never is", () => {
  const lines = [
    { id: 1, model: "whisper-large-v3-turbo" }, { id: 2 }, { id: 3, model: "whisper-large-v3-turbo" },
    { id: 4, model: "cohere-nano" }, { id: 5, model: "cohere-nano" }, { id: 6, model: "whisper-large-v3-turbo" },
  ];
  assert.deepEqual([...modelChanges(lines)], [4, 6]);
  assert.deepEqual([...modelChanges([{ id: 1 }, { id: 2 }])], []);
});

test("a transcript continued with TinyASR keeps the original model boundary", () => {
  const lines = [{ id: 1, model: "cohere-nano" }, { id: 2, model: "tinyasr-en-es-it-pt" }, { id: 3, model: "tinyasr-en-es-it-pt" }];
  assert.deepEqual([...modelChanges(lines)], [2]);
});
