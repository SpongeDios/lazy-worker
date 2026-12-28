import assert from "node:assert/strict";
import { test } from "node:test";
import { confirmedAs, peopleOf, personNumbers } from "./voice-names.ts";

test("a name joins two voices only when the person confirmed it for the other one", () => {
  const voices = { names: { v1: "Laura Méndez", v2: "Pedro Ruiz", v3: "Pedro Ruiz", you: "Ana Soto" }, known: ["v2", "v3"] };
  assert.equal(confirmedAs(voices, "v4", "laura  mendez"), "v1", "case, accents and spaces make no other person");
  assert.equal(confirmedAs(voices, "v1", "Laura Méndez"), undefined, "a voice never joins itself");
  assert.equal(confirmedAs(voices, "v4", "Pedro Ruiz"), undefined, "a guess by the sound of a voice is nobody's name yet");
  assert.equal(confirmedAs(voices, "v2", "Pedro Ruiz"), undefined, "two guesses of one name do not wait for each other");
  assert.equal(confirmedAs(voices, "v4", "Ana Soto"), undefined, "the person at the device is joined only from That's me");
});

test("the voices with one name are one person, and an unnamed one is numbered by its place in the meeting", () => {
  const proposal = (name: string) => ({ name, votes: 3, of: 4, program: "teams" as const });
  const voices = {
    names: { v2: "Laura Méndez", v40: "Pedro Ruiz" }, known: [], merged: { v5: "v2" },
    proposals: { v90: proposal("laura mendez"), v91: proposal("Laura Méndez") },
  };
  const speakers = ["v90", "you", "v2", "v5", null, "v40", "v144", "v91"];
  const people = peopleOf(speakers, voices, "Ana Soto");
  assert.deepEqual(people.map(person => person.id), ["v2", "you", "v40", "v144"], "the confirmed voice stands for the person");
  assert.deepEqual(people[0].voices, ["v2", "v90", "v91"]);
  const numbers = personNumbers(speakers, voices);
  assert.equal(numbers.get("v144"), 3);
  assert.equal(numbers.get("v91"), 1);
  assert.equal(numbers.has("you"), false);
});
