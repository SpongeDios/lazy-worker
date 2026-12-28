import { fill } from "../ui/dom";
import { confirmCard, type ConfirmCard } from "../ui/ui";
import type { Message } from "../i18n/messages";
import type { LiveVoices } from "./meeting-live";
import { confirmedAs, nameKey } from "./voice-names";

/**
 * Giving a voice a name, wherever a name is given: the ✓ of the transcript, the popover, Participants, and the floating
 * window. A name that a confirmed voice already has makes the two one, which cannot be undone, so a card asks at the button
 * that was pressed. Any other name goes through at once. The page of the floating window uses it too: it reaches the app
 * only through what the caller does in `apply`.
 */
export function voiceNaming(t: (key: Message) => string, className?: string) {
  let card: ConfirmCard | undefined;

  /** The question of a merge, at the button that asked for it. */
  function ask(from: HTMLElement, question: string, detail: string, onYes: () => void): void {
    card?.close();
    card = confirmCard({ question, detail, yes: t("voiceJoin"), yesIcon: "users", class: className, onYes });
    card.open(from);
  }

  return {
    ask,
    /**
     * Names `voice`, or asks first when a voice that the person confirmed has the name. `unnamed` is what the voice is called
     * without one, and `read` gives the voices as they are now.
     */
    give(from: HTMLElement, voice: string, unnamed: string, name: string, read: () => Pick<LiveVoices, "names" | "known"> | undefined, apply: () => void): void {
      const voices = read();
      if (!voices) return;
      const other = confirmedAs(voices, voice, name);
      if (other === undefined) return apply();
      // A voice that sounds like that person already shows the name: the question says which voice it is.
      const own = voices.names[voice];
      const label = own && nameKey(own) !== nameKey(name) ? own : unnamed;
      ask(from, fill(t("voiceJoinAsk"), { from: label, to: name }), fill(t("voiceJoinDetail"), { from: label, to: name }), () => {
        const now = read();
        // The other voice changed its name while the card was open: what the card asked is no longer what would happen.
        if (now && confirmedAs(now, voice, name) === other) apply();
      });
    },
    close: () => card?.close(),
  };
}
