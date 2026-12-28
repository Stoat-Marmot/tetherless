/** How far one of our own messages has got. We only know who confirmed it, not who has it. */
export const STATES = {
  waiting: "Waiting for a friend's app",
  reached: "Reached a friend's app",
  stopped: "Nobody confirmed this, and it is no longer being sent",
};
