import type { Company } from "./api";

const WORDS = {
  nobody:
    "You are not connected to anyone in the group yet, or still hearing what changed, so this has to wait. Someone else may be changing the group too, and then it would split.",
  nobody_for_long:
    "Nobody in the group has answered for over a week. If someone has changed the group meanwhile, this may split it. Only go on if you do not expect them back soon.",
  no_admin:
    "Nobody else who can change the group has been connected since you opened Tetherless or the PC slept. If one of them has changed it too, it may split for a while.",
};

/**
 * In front of any change to the group: whether others would hear of it. The app refuses it too. `later` is
 * whether waiting can help, which it cannot if the only other admin is the one they want to remove.
 */
export function Heard({ company, later = true }: { company: Company; later?: boolean }) {
  if (company === "enough") return null;
  return (
    <p className="heard" role="status">
      {WORDS[company]}
      {company === "no_admin" && later && " If this can wait, try again once one of them is connected."}
    </p>
  );
}
