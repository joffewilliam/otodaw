// The command tokenizer of editor/model/src/commands/mod.rs, in short, to check that a line the
// page builds reads back as the words it was built from.
export function tokenize(line: string): string[] {
  const toks: string[] = [];
  let cur = "";
  let quote: string | null = null;
  let quoted = false;
  for (const ch of line) {
    if (quote) {
      if (ch === quote) quote = null;
      else cur += ch;
    } else if (ch === '"' || ch === "'") {
      quote = ch;
      quoted = true;
    } else if (/\s/.test(ch)) {
      if (cur || quoted) toks.push(cur);
      cur = "";
      quoted = false;
    } else cur += ch;
  }
  if (cur || quoted) toks.push(cur);
  return toks;
}
