// Keep unedited source spellings (entities, whitespace, final newline).
// Verify the proposed local change against the actual destination RichEditor tree.
export function patchedSource(raw: string, before: string, after: string, verifies: (s: string) => boolean): string {
  if (before === after) return raw;
  const a = Array.from(before), b = Array.from(after);
  let left = 0, right = 0;
  while (left < a.length && left < b.length && a[left] === b[left]) left++;
  while (right < a.length - left && right < b.length - left &&
    a[a.length - right - 1] === b[b.length - right - 1]) right++;
  const prefix = a.slice(0, left).join("");
  const removed = a.slice(left, a.length - right).join("");
  const inserted = b.slice(left, b.length - right).join("");
  const anchor = removed + a.slice(a.length - right).join("");
  const positions = new Set<number>();
  if (raw.startsWith(prefix + removed)) positions.add(prefix.length);
  for (const end of ["", "\n"]) {
    if (raw.endsWith(anchor + end)) positions.add(raw.length - anchor.length - end.length);
  }
  const candidates = Array.from(positions, at => raw.slice(0, at) + inserted + raw.slice(at + removed.length));
  const valid = Array.from(new Set(candidates)).filter(verifies);
  if (valid.length !== 1) throw new Error("此富文本编辑无法保留原文，请撤销后在纯文本中编辑。");
  return valid[0];
}
