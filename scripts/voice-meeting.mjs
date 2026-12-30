// Isolated, invented speakers for the real speech path. Absolute start times keep the screen evidence on the same clock.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, parse } from "node:path";
import { fileURLToPath } from "node:url";
import { readWav, speak, wav } from "./speech-samples.mjs";

const voices = ["Eddy (Spanish (Mexico))", "Mónica", "Paulina"];
// The host is speaker 2, as in the AMI cases. The boards and notes are shown at seconds 13 and 25.
const lines = [
  [0.2, 2, "¿Puedes compartir la pantalla para ver el tablero?"],
  [4.1, 2, "Todavía no lo veo, inténtalo de nuevo."],
  [8.1, 2, "Ahora sí, gracias."],
  [10.3, 0, "Bien."],
  [11.2, 1, "Vale."],
  [12.2, 0, "Este es el tablero con el plan completo."],
  [15.7, 0, "Primero revisamos la idea, luego hacemos una prueba."],
  [20.2, 0, "¿Quién puede enseñar las notas de la reunión?"],
  [24.2, 1, "Aquí están las notas, junto a la lista de tareas."],
  [28.5, 1, "Nos queda decidir cuándo salimos."],
  [32.0, 1, "¿Lo dejamos para el viernes?"],
  [36.1, 2, "Sí, por la tarde."], [36.3, 0, "Espera."],
  [40.1, 2, "¿Y por la mañana?"], [40.3, 0, "No."], [40.3, 1, "Sí."],
  [44.2, 0, "Sí."], [44.2, 1, "Sí."],
  [48.0, 2, "Un momento, creo que hablamos todos al mismo tiempo."],
  [53.0, 0, "Yo prefiero la tarde porque tengo que terminar la prueba."],
  [58.0, 1, "De acuerdo, entonces nos vemos el viernes por la tarde."],
  [63.0, 2, "Perfecto. Anotemos la decisión y cerremos la reunión."],
  [68.5, 1, "Gracias."], [69.5, 0, "Adiós."],
];

function systemVoices(temp) {
  // say succeeds with a default voice when a requested one is unavailable. That would invalidate the speaker count.
  const installed = execFileSync("say", ["-v", "?"], { encoding: "utf8" }).split("\n");
  for (const voice of voices) {
    if (!installed.some(line => line.startsWith(voice) && /^\s+es_/.test(line.slice(voice.length)))) {
      throw new Error(`The synthetic call needs the Spanish system voice ${voice}.`);
    }
  }
  return lines.map(([start, person, text], index) => {
    const samples = speak(voices[person], text, join(temp, index + ".wav"));
    return { at: Math.round(start * 1000), person, text, samples };
  });
}

// Each FLAC stores the isolated turns in script order, with their natural pauses and different microphone levels.
const hashes = {
  "ideal-es": "42d9cbfda85d962e5ce9620b9f986c06db310df77c8cfe291905446911a87ddb",
  "ideal-en": "c9b7f896025408b224997c23e7047f42711f31e7d1061f920480fa1771144782",
  "typical-es": "b42a5327dc22c57ce924111b9b69d149abc6e0cc43330dcdfbefe4f3acf5459a",
  "typical-en": "313d0242b3e0dc991ea38473bf7caa09070cae54d54d5d5c120e5848a813b2d9",
  "chaos-es": "b242dc433bcb96d2e765eb958e34a1107e41e70cd5d2c56ef683c4224e6e86d3",
  "chaos-en": "6b51061d109dc72c2d8af3fac9d814b68f11ca75b0e71e11713e74a7d09ca645",
};
export const scenarios = Object.keys(hashes);

function recordedVoices(name, temp) {
  if (!Object.hasOwn(hashes, name)) throw new Error("Unknown recorded call.");
  const path = fileURLToPath(new URL(`./voice-meeting/chaos-${name.slice(-2)}`, import.meta.url));
  const decoded = join(temp, "turns.wav");
  execFileSync("afconvert", [path + ".flac", decoded, "-f", "WAVE", "-d", "LEI16"]);
  const bank = readWav(decoded);
  let offset = 0;
  // Start ms, person, duration ms, spoken text and optional [zero-based word, absolute ms] annotations.
  const turns = JSON.parse(readFileSync(path + ".json", "utf8")).map(([at, person, ms, text, marks]) => {
    const samples = bank.subarray(offset, offset + ms * 16);
    offset += ms * 16;
    if (ms % 20 || samples.length !== ms * 16) throw new Error("The timing does not match the recorded turns.");
    return { at, person, text, samples, marks };
  });
  if (offset !== bank.length) throw new Error("Unassigned audio in " + name);
  return turns;
}

// These short exchanges use the original clock in both scripts (the board, time, boxes and keys).
// Outside them the two calmer versions have the same pauses. Move complete clips, never stretch a voice.
const exchanges = [[13500, 18000], [25400, 28000], [34000, 35200], [45000, 50500], [55200, 56800]];
const observations = [[1000, 2], [5000, 2], [9000, 2], [13000, 0], [25000, 1]];

function arrange(turns, level) {
  const moments = observations.map(([ms]) => ms);
  if (level === "chaos" || level === "synth") return moments;
  const ends = Array(5).fill(0);
  let previous = 0, start = 0;
  for (const [i, turn] of turns.entries()) {
    const { at, person, samples } = turn;
    const end = Math.max(...ends);
    if (!i) start = at;
    else if (level === "typical" && exchanges.some(([a, b]) => a <= at && at < b)) {
      // Keep the interruption, with at most three concurrent clips and one second of overlap.
      const third = ends.toSorted((a, b) => b - a)[2];
      start = Math.max(start + Math.max(240, at - previous), end - 1000, ends[person], third);
    } else start = end + [280, 420, 220, 340][i % 4];
    const shift = start - at;
    const duration = samples.length / 16;
    for (const [index, [ms, speaker]] of observations.entries()) {
      if (person === speaker && at <= ms && ms < at + duration) moments[index] = ms + shift;
    }
    turn.at = start;
    turn.marks = turn.marks?.map(([word, ms]) => [word, ms + shift]);
    ends[person] = start + duration;
    previous = at;
  }
  return moments;
}

// The separation control changes only the placement of whole clips. Keep every original sample, pause and gain.
function sequence(turns) {
  const samples = new Int16Array(turns.reduce((n, turn) => n + turn.samples.length, 0));
  let offset = 0;
  for (const turn of turns) {
    samples.set(turn.samples, offset);
    offset += turn.samples.length;
  }
  return wav(samples);
}

export function syntheticMeeting(report, selection, { controls = false, sources = false } = {}) {
  const { dir, name } = parse(report);
  const file = join(dir, name + ".wav");
  if (file === report) throw new Error("Choose a JSON report name.");
  const temp = mkdtempSync(join(tmpdir(), "lw-voice-lines-"));
  try {
    const system = selection === "synth";
    const turns = system ? systemVoices(temp) : recordedVoices(selection, temp);
    const level = selection.split("-")[0];
    const moments = arrange(turns, level);
    const seconds = system ? 72 : Math.ceil(Math.max(...turns.map(t => t.at + t.samples.length / 16)) / 1000);
    const mix = new Int32Array(seconds * 16000);
    const activity = Array(mix.length / 320).fill(0);
    const active = Array(activity.length).fill(0);
    const last = Array(system ? 3 : 5).fill(0);
    const cues = turns.map(({ at: ms, person, text, samples, marks }) => {
      const at = ms * 16;
      if (ms % 20 || !Object.hasOwn(last, person) || at < last[person] || at + samples.length > mix.length) {
        throw new Error("Invalid or overlapping turns for the same speaker at " + ms);
      }
      last[person] = at + samples.length;
      for (let i = 0; i < samples.length; i++) mix[at + i] += system ? Math.trunc(samples[i] / voices.length) : samples[i];
      // Count 20 ms frames above -41 dBFS on each input separately. A clip's trailing silence is not cross-talk.
      const heard = [];
      for (let i = 0; i < samples.length; i += 320) {
        const frame = samples.subarray(i, i + 320);
        if (frame.reduce((sum, x) => sum + x * x, 0) < 300 ** 2 * frame.length) continue;
        const slot = (at + i) / 320;
        activity[slot]++;
        active[slot] |= 1 << person;
        heard.push(slot);
      }
      if (!heard.length) throw new Error("Silent turn at " + ms);
      for (const [, time] of marks ?? []) {
        if (!heard.includes(Math.floor(time / 20))) throw new Error("Word marked outside audible speech at " + time);
      }
      return { speaker: String(person), start: heard[0] / 50, end: (heard.at(-1) + 1) / 50, text, marks };
    });
    if (level !== "ideal" && activity.filter(n => n === 3).length < 5) throw new Error("Expected at least 100 ms of three simultaneous voices.");
    if (!system) {
      const overlap = activity.filter(n => n >= 2).length;
      if (level === "ideal" && overlap) throw new Error("The ordered control must have no overlap.");
      if (level === "typical" && (overlap < 200 || overlap > 400 || activity.some(n => n > 3))) {
        throw new Error("Expected 4–8 s of interruptions with at most three voices at once.");
      }
      if (level === "chaos" && (seconds !== 62 || overlap < 600 || activity.filter(n => n === 5).length < 10)) {
        throw new Error("Expected at least 12 s of overlap including 200 ms of all five voices.");
      }
      for (const [index, ms] of moments.entries()) {
        const speaking = cues.filter(c => c.start <= ms / 1000 && ms / 1000 < c.end);
        if (activity[ms / 20] !== 1 || speaking.length !== 1 || speaking[0].speaker !== String(observations[index][1])) {
          throw new Error("Unexpected speaker at " + ms);
        }
      }
    }
    if (mix.some(x => x > 32767 || x < -32768)) throw new Error("Clipped call.");
    const audio = wav(new Int16Array(mix));
    if (!system && createHash("sha256").update(audio).digest("hex") !== hashes[selection]) throw new Error("The call audio changed.");
    writeFileSync(file, audio, { flag: "wx" });
    // Test oracle only. Reconstruct each input at its actual gain and position in the call.
    if (sources) {
      for (const person of last.keys()) {
        const input = new Int16Array(mix.length);
        for (const t of turns.filter(t => t.person === person)) {
          input.set(system ? t.samples.map(x => Math.trunc(x / voices.length)) : t.samples, t.at * 16);
        }
        writeFileSync(join(dir, name + ".source-" + person + ".wav"), wav(input), { flag: "wx" });
      }
    }
    if (controls) {
      writeFileSync(join(dir, name + "-serial.wav"), sequence(turns), { flag: "wx" });
      writeFileSync(join(dir, name + "-grouped.wav"), sequence(turns.toSorted((a, b) => a.person - b.person)), { flag: "wx" });
    } else {
      console.log("Synthetic call", file);
    }
    return JSON.stringify({ cues, activity, active, sightings: moments.slice(0, 3), slides: moments.slice(3) });
  } finally {
    rmSync(temp, { recursive: true, force: true });
  }
}
