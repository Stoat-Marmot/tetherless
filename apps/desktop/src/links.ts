// Finding links in messages. Anyone in the group can write anything, so what is shown has to be where
// the link really goes.

/** `url` is what opens. `shown` says where that is. */
export type Link = { url: string; shown: string };

/** How many a message can have, so that one cannot make the window look up thousands. */
export const MOST = 50;
/**
 * It ends at a space, a character that cannot be seen, an emoji, or what people write around a link or
 * between two. Persian and other scripts need the two joiners inside words, though they cannot be seen.
 */
const LINK =
  /(?:(?<![a-z0-9_])https?:\/\/|(?<![a-z0-9_@./\\-])www\.)(?:(?!\]\(|[,;|](?:https?:\/\/|www\.))[^\s\p{C}\p{Emoji_Presentation}<>"“”«»、。，！？；：（）「」『』【】《》]|(?<=[\p{L}\p{M}])[\u200c\u200d](?=\p{L}))+/giu;

/** Without what belongs to the sentence, such as a full stop, or a bracket that was opened before the link. */
function trimmed(text: string) {
  const extra = { ")": 0, "]": 0, "}": 0 };
  for (const [open, close] of ["()", "[]", "{}"] as unknown as [string, keyof typeof extra][]) {
    extra[close] = text.split(close).length - text.split(open).length;
  }
  let end = text.length;
  for (; end; end--) {
    const last = text[end - 1]!;
    if (last in extra && extra[last as keyof typeof extra] > 0) extra[last as keyof typeof extra]--;
    else if (!".,:;!?'’*`~|…".includes(last)) break;
  }
  return text.slice(0, end);
}

/** Null if it should stay ordinary text. */
function read(text: string): Link | null {
  const www = /^www\./i.test(text);
  if (www && !/^www\.[^./?#]+\.[^./?#]/i.test(text)) return null;
  const whole = www ? `https://${text}` : text;
  const url = URL.parse(whole);
  // In https://google.com@bad.com, all before the @ is only a name to sign in with.
  if (!url || url.username || url.password || /^[^/]*\/\/[^/?#\\]*@/.test(whole)) return null;
  // The browser turns look-alike letters into a code, and other ways to write an address into the usual
  // one. If it changed anything up to the first slash, they see what it made of it.
  const site = `${url.protocol}//${url.host}`;
  const same = whole.slice(0, site.length).toLowerCase() === site && /^(?:$|[/?#])/.test(whole.slice(site.length));
  return { url: url.href, shown: same ? text : url.href };
}

/** A text with each link taken out of it, in order. `left` is how many more its message can have. */
export function links(text: string, left = { links: MOST }): (string | Link)[] {
  const found: (string | Link)[] = [];
  let from = 0;
  for (const match of text.matchAll(LINK)) {
    if (left.links-- <= 0) break;
    const typed = trimmed(match[0]);
    const link = read(typed);
    if (!link) continue;
    if (match.index > from) found.push(text.slice(from, match.index));
    found.push(link);
    from = match.index + typed.length;
  }
  if (from < text.length) found.push(text.slice(from));
  return found;
}
