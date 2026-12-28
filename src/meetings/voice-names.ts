import type { LiveVoices } from "../bridge/meeting-types";

/** A name as the app compares it (`same_person` in `naming/mod.rs`): without case, accents or extra spaces. */
export const nameKey = (name: string): string => name.trim().replace(/\s+/gu, " ").toLowerCase().normalize("NFD").replace(/\p{M}/gu, "");

/**
 * The other voice that the person confirmed under `name`, which `voice` would join. A name that the app only guessed from
 * how a voice sounds (`known`) is nobody's yet, so it joins nothing: `Naming::identify` takes the same decision.
 */
export function confirmedAs(voices: Pick<LiveVoices, "names" | "known">, voice: string, name: string): string | undefined {
  return Object.keys(voices.names).find(other => other !== voice && other !== "you" && !voices.known.includes(other) && nameKey(voices.names[other]) === nameKey(name));
}

type Voices = Pick<LiveVoices, "names" | "proposals" | "merged"> & Partial<Pick<LiveVoices, "known">>;

/** Somebody of a meeting: the voice that stands for them, and every voice that has their name, that one first. */
export type Person = { id: string; voices: string[] };

/**
 * The people behind the voices, in the order they first spoke. Two voices with one name, confirmed or waiting for a yes, are
 * one person: the diarization often hears somebody as two, and the person has not joined them yet.
 */
export function peopleOf(speakers: Iterable<string | null>, voices: Voices, owner?: string | null): Person[] {
  const sure = (id: string) => (id === "you" ? 3 : voices.names[id] === undefined ? 0 : voices.known?.includes(id) ? 1 : 2);
  const groups = new Map<string, string[]>();
  for (const speaker of speakers) {
    if (!speaker) continue;
    const id = voices.merged?.[speaker] ?? speaker;
    const name = id === "you" ? owner : voices.names[id] ?? voices.proposals[id]?.name;
    const key = name ? `name:${nameKey(name)}` : id;
    const group = groups.get(key);
    if (!group) groups.set(key, [id]);
    else if (!group.includes(id)) group.push(id);
  }
  return [...groups.values()].map(ids => {
    const all = [...ids].sort((a, b) => sure(b) - sure(a));
    return { id: all[0], voices: all };
  });
}

/**
 * The n of "Persona n" of each voice: its place among the people of the meeting, by the number of their voice. The number of a
 * voice itself grows with each pass that finds the voices again, so it says nothing to a person. `Roster::rank` in
 * `summary/people.rs` counts the same way.
 */
export function personNumbers(speakers: Iterable<string | null>, voices: Voices): Map<string, number> {
  const number = (id: string) => Number(id.slice(1));
  const people = peopleOf(speakers, voices).map(person => person.voices.filter(id => /^v\d+$/.test(id))).filter(ids => ids.length > 0);
  const first = (ids: string[]) => Math.min(...ids.map(number));
  people.sort((a, b) => first(a) - first(b));
  return new Map(people.flatMap((ids, at) => ids.map(id => [id, at + 1] as const)));
}
