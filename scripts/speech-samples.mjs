// The speech and speaker labs use the same mono PCM format.
import { spawnSync } from "node:child_process";
import fs from "node:fs";

export function speak(voice, text, file) {
  const made = spawnSync("say", ["-v", voice, "-o", file, "--file-format=WAVE", "--data-format=LEI16@16000", text]);
  if (made.status !== 0) throw new Error(`say failed for ${voice}: ${made.stderr}`);
  return readWav(file);
}

/** The samples (16-bit mono, 16 kHz) of a WAV written by say or afconvert. */
export function readWav(file) {
  const bytes = fs.readFileSync(file);
  let at = 12;
  while (at + 8 <= bytes.length) {
    const id = bytes.toString("ascii", at, at + 4);
    const size = bytes.readUInt32LE(at + 4);
    if (id === "data") return new Int16Array(bytes.buffer.slice(bytes.byteOffset + at + 8, bytes.byteOffset + at + 8 + size));
    at += 8 + size + (size % 2);
  }
  throw new Error(`no data in ${file}`);
}

export function wav(samples) {
  const header = Buffer.alloc(44);
  header.write("RIFF", 0); header.writeUInt32LE(36 + samples.length * 2, 4); header.write("WAVEfmt ", 8);
  header.writeUInt32LE(16, 16); header.writeUInt16LE(1, 20); header.writeUInt16LE(1, 22);
  header.writeUInt32LE(16000, 24); header.writeUInt32LE(32000, 28); header.writeUInt16LE(2, 32); header.writeUInt16LE(16, 34);
  header.write("data", 36); header.writeUInt32LE(samples.length * 2, 40);
  return Buffer.concat([header, Buffer.from(samples.buffer, samples.byteOffset, samples.byteLength)]);
}
