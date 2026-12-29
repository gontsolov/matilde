// Where the notes beside a shared note sit, so none of them overlap.

export const CARD_GAP = 12;

export interface MarginCard {
  /** Top of the passage the card belongs to. */
  top: number;
  height: number;
}

/**
 * Tops for cards in reading order: each beside its passage, or just under the card before it.
 * The pinned card keeps its place and the ones above it move up, as far as the page allows.
 */
export function placeCards(cards: MarginCard[], pinned: number | null): number[] {
  const tops: number[] = [];
  let free = 0;
  cards.forEach((card, index) => {
    const needed = cards.slice(0, index).reduce((sum, earlier) => sum + earlier.height + CARD_GAP, 0);
    const top = index === pinned ? Math.max(card.top, needed) : Math.max(card.top, free);
    tops.push(top);
    free = top + card.height + CARD_GAP;
  });
  if (pinned !== null) {
    let limit = tops[pinned] ?? 0;
    for (let index = pinned - 1; index >= 0; index -= 1) {
      const card = cards[index];
      if (!card) continue;
      tops[index] = Math.min(tops[index] ?? 0, limit - CARD_GAP - card.height);
      limit = tops[index] ?? 0;
    }
  }
  return tops;
}
