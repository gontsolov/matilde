// The reader page's client logic (https://matilde.page/r/<id>#k=<key>).
// The link key in the fragment never leaves this browser: it decrypts the snapshot locally and
// encrypts any note the reader leaves. The server only ever sees ciphertext.

import { base64urlToBytes, decryptSnapshot, encryptComment, parseShareLocation, type MarginComment, type MarginSnapshot } from "./crypto";
import {
  anchorForBlock,
  anchorForSelection,
  displayQuote,
  parseBlocks,
  renderBlockHTML,
  type Block,
  type SelectionAnchor,
} from "./markdown";
import { placeCards } from "./margin";

const SYNC_BASE_FALLBACK = "https://sync.matilde.page/v1";
const MAX_NOTE_LENGTH = 2000;
const MAX_NAME_LENGTH = 60;
const NAME_STORAGE_KEY = "matilde.reader.name";
const FALLBACK_AUTHOR = "A reader";

interface SentNote {
  id: string;
  author: string;
  body: string;
  quote: string;
  blockIndex: number;
  createdAt: number;
}

export interface ReaderOptions {
  document?: Document;
  window?: Window;
  fetch?: typeof fetch;
  syncBase?: string;
}

type AnchorStatus = "loading" | "ready" | "error";

export function initReader(options: ReaderOptions = {}): void {
  const doc = options.document ?? document;
  const win = options.window ?? window;
  const fetchImpl: typeof fetch = options.fetch ?? ((input, init) => win.fetch(input, init));
  const syncBase = (options.syncBase ?? doc.body.dataset.syncBase ?? SYNC_BASE_FALLBACK).replace(/\/+$/, "");

  const main = byId<HTMLElement>(doc, "reader-main");
  const statusTitle = byId<HTMLElement>(doc, "reader-status-title");
  const statusText = byId<HTMLElement>(doc, "reader-status-text");
  const sheet = byId<HTMLElement>(doc, "reader-sheet");
  const titleEl = byId<HTMLElement>(doc, "reader-title");
  const goalEl = byId<HTMLElement>(doc, "reader-goal");
  const goalText = byId<HTMLElement>(doc, "reader-goal-text");
  const bodyEl = byId<HTMLElement>(doc, "reader-body");
  const picker = byId<HTMLElement>(doc, "reader-picker");
  const pickerButton = byId<HTMLButtonElement>(doc, "reader-picker-button");

  let shareId = "";
  let linkKey: Uint8Array | null = null;
  let snapshot: MarginSnapshot | null = null;
  let blocks: Block[] = [];
  let rows: HTMLElement[] = [];
  const notesByBlock = new Map<number, SentNote[]>();
  let composer: { blockIndex: number; anchor: SelectionAnchor } | null = null;
  let pendingSelection: { blockIndex: number; text: string } | null = null;
  let selectionTimer: number | undefined;
  let rememberedName = "";
  try {
    rememberedName = win.localStorage.getItem(NAME_STORAGE_KEY) ?? "";
  } catch {
    rememberedName = "";
  }

  function setStatus(state: AnchorStatus, title: string, text?: string): void {
    main.dataset.state = state;
    statusTitle.textContent = title;
    if (text) {
      statusText.textContent = text;
      statusText.hidden = false;
    } else {
      statusText.textContent = "";
      statusText.hidden = true;
    }
    if (state !== "ready") {
      sheet.hidden = true;
      hidePicker();
    }
  }

  function hidePicker(): void {
    picker.hidden = true;
    pendingSelection = null;
  }

  async function start(): Promise<void> {
    const location = parseShareLocation(win.location.pathname, win.location.hash);
    if (!location.ok) {
      setStatus(
        "error",
        "This link is incomplete.",
        location.reason === "key"
          ? "Ask for the whole link again, including everything after the #."
          : "Check that the whole link was copied.",
      );
      return;
    }
    shareId = location.shareId;
    linkKey = location.key;
    setStatus("loading", "Opening…");

    let response: Response;
    try {
      response = await fetchImpl(`${syncBase}/public/shares/${encodeURIComponent(shareId)}`, { headers: { Accept: "application/json" } });
    } catch {
      setStatus("error", "Couldn’t reach the server.", "Check your connection and try again.");
      return;
    }
    if (response.status === 404) {
      setStatus("error", "This link is no longer available.", "It may have expired or been revoked.");
      return;
    }
    if (!response.ok) {
      setStatus("error", "Couldn’t open this note.", "The server had a problem. Try again in a moment.");
      return;
    }

    let ciphertextText: unknown;
    try {
      ciphertextText = ((await response.json()) as { ciphertext?: unknown }).ciphertext;
    } catch {
      ciphertextText = undefined;
    }
    const envelope = typeof ciphertextText === "string" ? base64urlToBytes(ciphertextText) : null;
    if (!envelope) {
      setStatus("error", "Couldn’t open this note.", "The server sent something unexpected. Try again in a moment.");
      return;
    }

    let opened: MarginSnapshot;
    try {
      opened = await decryptSnapshot(envelope, shareId, linkKey);
    } catch {
      setStatus("error", "This link can’t be opened.", "Make sure you copied the whole link, including everything after the #.");
      return;
    }
    snapshot = opened;
    render();
  }

  function render(): void {
    if (!snapshot) return;
    doc.title = `${snapshot.title || "Untitled"} · Matilde`;
    titleEl.textContent = snapshot.title || "Untitled";
    if (snapshot.goal) {
      goalText.textContent = snapshot.goal;
      goalEl.hidden = false;
    } else {
      goalEl.hidden = true;
    }

    blocks = parseBlocks(snapshot.body);
    rows = blocks.map((block, index) => {
      const row = doc.createElement("div");
      row.className = "reader-row";
      row.classList.add(`is-${block.kind}`);
      const textCell = doc.createElement("div");
      textCell.className = "reader-text-cell";
      textCell.innerHTML = renderBlockHTML(block, index);
      const side = doc.createElement("div");
      side.className = "reader-side";
      row.append(textCell, side);
      return row;
    });
    bodyEl.replaceChildren(...rows);

    loadSessionNotes();
    for (const index of notesByBlock.keys()) renderSide(index);

    sheet.hidden = false;
    main.dataset.state = "ready";
    layoutMargin();
    wireInteractions();
  }

  // MARK: Notes and composer

  function renderSide(index: number): void {
    const row = rows[index];
    if (!row) return;
    const side = row.querySelector<HTMLElement>(".reader-side");
    if (!side) return;
    side.replaceChildren();
    const notes = notesByBlock.get(index) ?? [];
    for (const note of notes) side.append(noteCard(note));
    const composing = composer?.blockIndex === index;
    if (composing && composer) side.append(composerCard(composer.anchor));
    row.classList.toggle("has-notes", notes.length > 0 || composing);
    layoutMargin();
  }

  /**
   * In the wide layout notes float in the margin, so they never open a gap in the text. Notes
   * that would overlap move apart, and the one being written stays beside its passage.
   */
  function layoutMargin(): void {
    const sides = rows.flatMap((row, index) => {
      const side = row.querySelector<HTMLElement>(".reader-side");
      return side && side.childElementCount > 0 ? [{ index, row, side }] : [];
    });
    const first = sides[0];
    if (!first || win.getComputedStyle(first.side).position !== "absolute") {
      for (const { side } of sides) side.style.top = "";
      bodyEl.style.minHeight = "";
      return;
    }
    const cards = sides.map(({ row, side }) => ({ top: row.offsetTop, height: side.offsetHeight }));
    const pinned = sides.findIndex(({ index }) => index === composer?.blockIndex);
    const tops = placeCards(cards, pinned < 0 ? null : pinned);
    let bottom = 0;
    sides.forEach(({ row, side }, at) => {
      const top = tops[at] ?? 0;
      side.style.top = `${top - row.offsetTop}px`;
      bottom = Math.max(bottom, top + side.offsetHeight);
    });
    bodyEl.style.minHeight = `${bottom}px`;
  }

  function noteCard(note: SentNote): HTMLElement {
    const card = doc.createElement("div");
    card.className = "reader-card";
    const quote = doc.createElement("div");
    quote.className = "reader-card-quote";
    quote.textContent = displayQuote(note.quote);
    const meta = doc.createElement("div");
    meta.className = "reader-card-meta";
    const author = doc.createElement("span");
    author.className = "reader-card-author";
    author.textContent = note.author;
    const sent = doc.createElement("span");
    sent.className = "reader-card-sent";
    sent.textContent = "Sent";
    meta.append(author, sent);
    const body = doc.createElement("p");
    body.className = "reader-card-body";
    body.textContent = note.body;
    card.append(quote, meta, body);
    return card;
  }

  function composerCard(anchor: SelectionAnchor): HTMLElement {
    const form = doc.createElement("form");
    form.className = "reader-card reader-composer";
    const quote = doc.createElement("div");
    quote.className = "reader-card-quote";
    quote.textContent = displayQuote(anchor.quote);

    const textarea = doc.createElement("textarea");
    textarea.className = "reader-composer-text";
    textarea.rows = 6;
    textarea.maxLength = MAX_NOTE_LENGTH;
    textarea.placeholder = "Add a note…";
    textarea.setAttribute("aria-label", "Your note");

    const name = doc.createElement("input");
    name.className = "reader-composer-name";
    name.type = "text";
    name.maxLength = MAX_NAME_LENGTH;
    name.placeholder = "Your name (optional)";
    name.value = rememberedName;
    name.autocomplete = "name";
    name.setAttribute("aria-label", "Your name (optional)");
    // Return in the name goes on to the note instead of sending an empty one.
    name.addEventListener("keydown", (event) => {
      if (event.key !== "Enter" || event.isComposing) return;
      event.preventDefault();
      textarea.focus();
    });

    const error = doc.createElement("p");
    error.className = "reader-composer-error";
    error.hidden = true;

    const actions = doc.createElement("div");
    actions.className = "reader-composer-actions";
    const send = doc.createElement("button");
    send.type = "submit";
    send.className = "reader-button reader-button-primary";
    send.textContent = "Send note";
    const cancel = doc.createElement("button");
    cancel.type = "button";
    cancel.className = "reader-button";
    cancel.textContent = "Cancel";
    cancel.addEventListener("click", () => closeComposer());
    actions.append(send, cancel);

    form.append(quote, name, textarea, error, actions);
    form.addEventListener("submit", (event) => {
      event.preventDefault();
      void submitNote(anchor, form);
    });
    return form;
  }

  function openComposer(blockIndex: number, anchor: SelectionAnchor | null): void {
    if (!anchor) return;
    hidePicker();
    const selection = win.getSelection();
    if (selection) selection.removeAllRanges();
    const previous = composer?.blockIndex;
    composer = { blockIndex, anchor };
    if (previous !== undefined && previous !== blockIndex) renderSide(previous);
    renderSide(blockIndex);
    const textarea = rows[blockIndex]?.querySelector<HTMLTextAreaElement>(".reader-composer-text");
    textarea?.focus();
  }

  function closeComposer(): void {
    const index = composer?.blockIndex;
    composer = null;
    if (index !== undefined) renderSide(index);
  }

  async function submitNote(anchor: SelectionAnchor, form: HTMLFormElement): Promise<void> {
    if (!snapshot || !linkKey) return;
    const textarea = form.querySelector<HTMLTextAreaElement>(".reader-composer-text");
    const nameInput = form.querySelector<HTMLInputElement>(".reader-composer-name");
    const error = form.querySelector<HTMLElement>(".reader-composer-error");
    const send = form.querySelector<HTMLButtonElement>('button[type="submit"]');
    if (!textarea || !nameInput || !error || !send) return;
    const text = textarea.value.trim().slice(0, MAX_NOTE_LENGTH);
    if (!text) {
      textarea.focus();
      return;
    }
    const author = nameInput.value.trim().slice(0, MAX_NAME_LENGTH) || FALLBACK_AUTHOR;
    rememberedName = author === FALLBACK_AUTHOR ? "" : author;
    try {
      win.localStorage.setItem(NAME_STORAGE_KEY, rememberedName);
    } catch {
      // Names are remembered only as a convenience.
    }

    const comment: MarginComment = {
      id: crypto.randomUUID(),
      author,
      body: text,
      quote: anchor.quote,
      prefix: anchor.prefix,
      suffix: anchor.suffix,
      createdAt: Date.now(),
    };
    send.disabled = true;
    send.textContent = "Sending…";
    error.hidden = true;
    try {
      const ciphertext = await encryptComment(comment, shareId, linkKey);
      const response = await fetchImpl(`${syncBase}/public/shares/${encodeURIComponent(shareId)}/comments`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ id: comment.id, ciphertext }),
      });
      if (!response.ok) throw new Error(`http_${response.status}`);
      const list = notesByBlock.get(anchor.blockIndex) ?? [];
      list.push({ id: comment.id, author, body: text, quote: anchor.quote, blockIndex: anchor.blockIndex, createdAt: comment.createdAt });
      notesByBlock.set(anchor.blockIndex, list);
      saveSessionNotes();
      composer = null;
      renderSide(anchor.blockIndex);
    } catch {
      send.disabled = false;
      send.textContent = "Send note";
      error.textContent = "Couldn’t send your note. Check your connection and try again.";
      error.hidden = false;
      layoutMargin();
    }
  }

  function sessionKey(): string {
    return `matilde-reader:${shareId}`;
  }

  function loadSessionNotes(): void {
    try {
      const raw = win.sessionStorage.getItem(sessionKey());
      if (!raw) return;
      const parsed: unknown = JSON.parse(raw);
      if (!Array.isArray(parsed)) return;
      for (const item of parsed) {
        if (typeof item !== "object" || item === null) continue;
        const note = item as Partial<SentNote>;
        if (
          typeof note.id !== "string" ||
          typeof note.author !== "string" ||
          typeof note.body !== "string" ||
          typeof note.quote !== "string" ||
          typeof note.createdAt !== "number" ||
          typeof note.blockIndex !== "number" ||
          !blocks[note.blockIndex]
        ) {
          continue;
        }
        const list = notesByBlock.get(note.blockIndex) ?? [];
        list.push({ id: note.id, author: note.author, body: note.body, quote: note.quote, blockIndex: note.blockIndex, createdAt: note.createdAt });
        notesByBlock.set(note.blockIndex, list);
      }
    } catch {
      // Session notes are a convenience; ignore unreadable storage.
    }
  }

  function saveSessionNotes(): void {
    try {
      win.sessionStorage.setItem(sessionKey(), JSON.stringify([...notesByBlock.values()].flat()));
    } catch {
      // Storage may be unavailable (private browsing); notes are still sent.
    }
  }

  // MARK: Selection and clicks

  function clearSelectionTimer(): void {
    if (selectionTimer !== undefined) {
      win.clearTimeout(selectionTimer);
      selectionTimer = undefined;
    }
  }

  function updateSelection(): void {
    if (!snapshot || main.dataset.state !== "ready") return;
    const selection = win.getSelection();
    if (!selection || selection.isCollapsed || selection.rangeCount === 0) {
      hidePicker();
      return;
    }
    const text = selection.toString();
    if (!text.trim()) {
      hidePicker();
      return;
    }
    const range = selection.getRangeAt(0);
    const node = range.commonAncestorContainer;
    const element = node.nodeType === Node.ELEMENT_NODE ? (node as Element) : node.parentElement;
    const blockEl = element?.closest("[data-block]");
    if (!blockEl || !bodyEl.contains(blockEl)) {
      hidePicker();
      return;
    }
    const blockIndex = Number((blockEl as HTMLElement).dataset.block);
    if (!Number.isFinite(blockIndex) || !blocks[blockIndex]) {
      hidePicker();
      return;
    }
    pendingSelection = { blockIndex, text };
    const rect = range.getBoundingClientRect();
    const left = Math.min(Math.max(12, rect.right + 8), Math.max(12, win.innerWidth - 136));
    const top = Math.min(Math.max(12, rect.bottom + 8), Math.max(12, win.innerHeight - 48));
    picker.style.left = `${Math.round(left)}px`;
    picker.style.top = `${Math.round(top)}px`;
    picker.hidden = false;
  }

  function scheduleSelectionUpdate(): void {
    clearSelectionTimer();
    selectionTimer = win.setTimeout(updateSelection, 120);
  }

  function wireInteractions(): void {
    // Text reflows with the window and the font; the note field can be dragged taller.
    win.addEventListener("resize", layoutMargin);
    void doc.fonts?.ready.then(layoutMargin);
    bodyEl.addEventListener("mouseup", (event) => {
      if (event.target instanceof Element && event.target.closest(".reader-composer")) layoutMargin();
    });
    doc.addEventListener("selectionchange", scheduleSelectionUpdate);
    bodyEl.addEventListener("mouseup", () => {
      clearSelectionTimer();
      selectionTimer = win.setTimeout(updateSelection, 0);
    });
    win.addEventListener("scroll", () => {
      if (!picker.hidden) hidePicker();
    }, { passive: true });

    // Keep the selection while pressing the pill, then anchor the note to it.
    pickerButton.addEventListener("mousedown", (event) => event.preventDefault());
    pickerButton.addEventListener("click", () => {
      if (!pendingSelection || !snapshot) return;
      const { blockIndex, text } = pendingSelection;
      const block = blocks[blockIndex];
      if (!block) return;
      openComposer(blockIndex, anchorForSelection(snapshot.body, block, blockIndex, text));
    });

    // With no selection, clicking a block leaves a note on the whole paragraph.
    bodyEl.addEventListener("click", (event) => {
      const target = event.target;
      if (!(target instanceof Element) || !snapshot) return;
      if (target.closest("a")) return;
      const selection = win.getSelection();
      if (selection && !selection.isCollapsed && selection.toString().trim()) return;
      const blockEl = target.closest("[data-block]");
      if (!blockEl || !bodyEl.contains(blockEl)) return;
      const blockIndex = Number((blockEl as HTMLElement).dataset.block);
      const block = blocks[blockIndex];
      if (!block || block.kind === "rule") return;
      openComposer(blockIndex, anchorForBlock(snapshot.body, block, blockIndex));
    });

    doc.addEventListener("keydown", (event) => {
      if (event.key !== "Escape") return;
      if (!picker.hidden) hidePicker();
      else if (composer) closeComposer();
    });
  }

  void start();
}

function byId<T extends HTMLElement>(doc: Document, id: string): T {
  const node = doc.getElementById(id);
  if (!node) throw new Error(`Reader page is missing #${id}`);
  return node as T;
}

