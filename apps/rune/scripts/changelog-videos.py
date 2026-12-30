#!/usr/bin/env python3
"""Render a changelog film: a fixed, square 8-second film of one Matilde feature.

Every film has the same house format, enforced here and not chosen per script:

  * 1080 x 1080, 60 fps, 8.0 seconds exactly, H.264 yuv420p, faststart, silent, at most 2 MB
  * light paper only, in Matilde's own palette (paper, olive-gray ink, brown accent)
  * the same tight crop of the writing page (no window frame, sidebar or toolbar)
  * a still opening beat (about 1 s), the one action (about 5 s), a calm hold (about 2 s)
  * one short Newsreader caption and a small quiet "Matilde" wordmark, in the same place and
    visible from the first frame so the first frame reads as a poster
  * a quiet pointer only when the action needs one

A film is a small JSON script beside the changelog it belongs to:

    apps/rune/changelog/videos/<version>/<name>.video.json   (Matilde Beta notes)
    changelog/videos/<version>/<name>.video.json             (matilde.page releases)

The script names the sample notes, the timed actions (move, click, type, key, menu, pause),
the caption and the poster time. The pipeline drives the real Matilde Beta window headlessly
through Rune (--scene film, --script), crops its writing page, adds the caption, pointer and
wordmark, and writes:

    apps/web/public/videos/<version>/<name>/film.mp4
    apps/web/public/videos/<version>/<name>/poster.png

Usage:
    python3 apps/rune/scripts/changelog-videos.py --version 0.1.4
    python3 apps/rune/scripts/changelog-videos.py finished-seal
    python3 apps/rune/scripts/changelog-videos.py --list

Needs the built beta binary (cd apps/rune && cargo build --locked), ffmpeg with libx264 and Pillow.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
import random
import shutil
import subprocess
import sys
import tempfile
from dataclasses import dataclass, field
from pathlib import Path

try:
    from PIL import Image, ImageDraw, ImageFilter, ImageFont
except ImportError:
    sys.exit("changelog-videos: needs Pillow (python3 -m pip install pillow)")

ROOT = Path(__file__).resolve().parents[3]
BETA_SCRIPTS = ROOT / "apps/rune/changelog/videos"
SITE_SCRIPTS = ROOT / "changelog/videos"
WEB_PUBLIC = ROOT / "apps/web/public/videos"
CAPTION_FONT = ROOT / "apps/rune/assets/fonts/Newsreader-Italic.ttf"
WORDMARK_FONT = ROOT / "apps/rune/assets/fonts/Newsreader.ttf"

# ---- House format (fixed for every film; not options) -----------------------------------------
SIZE = 1080
FPS = 60
DURATION = 8.0
FRAMES = int(round(DURATION * FPS))
MAX_BYTES = 2 * 1024 * 1024
WINDOW = (1240, 820)  # the real 1240x820 app window; the film crops this fixed square of its page
RAW_SCALE = 2  # film the app at 2x, then crop and sample down to 1080 for crisp text
VIEW = (390, 90, 720, 720)  # x, y, side, side in window points: the writing page, no chrome
OPENING_MIN = 0.9   # the first action can start after about a second of still opening beat
ACTION_MAX = 6.2    # everything settles by here, leaving about two seconds of calm hold
LOOP_DISSOLVE = 0.4  # final soft dissolve back to the opening frame for a quiet loop
MIN_SIDE_MARGIN = 54  # px: the writing page's left margin in the 1080 square
SPACE_ABOVE_CAPTION = 862  # px: the area the subject is centred in, above the caption

# Matilde's light Paper palette (apps/rune/src/theme.rs: Paper::of(false)).
PAPER = (249, 246, 239)
INK = (61, 64, 56)
MUTED = (122, 122, 110)
ACCENT = (122, 82, 59)
LINK = (176, 82, 36)

CAPTION_SIZE = 32
CAPTION_Y = 906
WORDMARK_SIZE = 16
WORDMARK_Y = 1030
WORDMARK_TRACK = 1.7  # extra letter spacing, quiet and small
WORDMARK = "Matilde"

SCRIPT_KEYS = {"title", "description", "caption", "now", "poster_at", "scene", "pointer", "actions"}
SCENE_KEYS = {"screen", "active", "notes", "lead"}
NOTE_KEYS = {"title", "goal", "body", "folder", "edited"}
POINTER_KEYS = {"start"}
ACTION_KEYS = {
    "move": {"at", "type", "to", "dur"},
    "click": {"at", "type", "hold"},
    "type": {"at", "type", "text", "every", "jitter"},
    "key": {"at", "type", "key"},
    "menu": {"at", "type", "menu"},
    "pause": {"at", "type", "dur"},
}
COPY_BANNED = ("by us", "filip", "we can't read", "we cannot read", "not even us")


def smoothstep(x: float) -> float:
    x = max(0.0, min(1.0, x))
    return x * x * (3.0 - 2.0 * x)


def lerp(a: float, b: float, f: float) -> float:
    return a + (b - a) * f


def parse_now(text: str | None) -> int:
    """The script's fixed 'today' as Unix seconds (UTC), so seal dates never change by day."""
    if not text:
        return 1798632000  # 2026-12-30T12:00:00Z, the day Matilde Beta 0.1.4 was written
    from datetime import datetime, timezone

    value = text.strip()
    if value.endswith("Z"):
        value = value[:-1] + "+00:00"
    day = datetime.fromisoformat(value)
    if day.tzinfo is None:
        day = day.replace(tzinfo=timezone.utc)
    return int(day.timestamp())


@dataclass
class Video:
    version: str
    name: str
    path: Path
    kind: str  # "beta" or "site"

    def folder(self) -> str:
        """The public video folder: beta-0.1.4 for beta notes, or the version for a release."""
        return f"beta-{self.version}" if self.kind == "beta" else self.version

    def output_dir(self) -> Path:
        return WEB_PUBLIC / self.folder() / self.name


def find_videos() -> list[Video]:
    found: list[Video] = []
    for root, kind in ((BETA_SCRIPTS, "beta"), (SITE_SCRIPTS, "site")):
        if not root.exists():
            continue
        for path in sorted(root.glob("*/*.video.json")):
            found.append(Video(path.parent.name, path.name[: -len(".video.json")], path, kind))
    return found


def select(videos: list[Video], version: str | None, name: str | None) -> list[Video]:
    chosen = videos
    if version:
        chosen = [v for v in chosen if v.version == version]
    if name:
        chosen = [v for v in chosen if v.name == name]
    return chosen


class ScriptError(ValueError):
    pass


def fail(video: Video, message: str) -> None:
    raise ScriptError(f"{video.version}/{video.name}: {message}")


def validate(video: Video, script: dict) -> None:
    """Enforce the house format before anything is rendered."""
    if not isinstance(script, dict):
        fail(video, "the script must be a JSON object")
    extra = set(script) - SCRIPT_KEYS
    if extra:
        fail(video, f"{', '.join(sorted(extra))} is not part of the house format (allowed: {', '.join(sorted(SCRIPT_KEYS))})")
    caption = script.get("caption")
    if not isinstance(caption, str) or not caption.strip():
        fail(video, "every film needs one short caption")
    if "\n" in caption or len(caption) > 70:
        fail(video, "the caption is one short line (at most 70 characters)")
    lowered = caption.lower()
    for banned in COPY_BANNED:
        if banned in lowered:
            fail(video, f'the caption uses "{banned}"; keep the copy friendly and about the person')
    if any(ch.isdigit() for ch in caption):
        fail(video, "the caption has no numbers or version numbers")
    font = ImageFont.truetype(str(CAPTION_FONT), CAPTION_SIZE)
    if font.getlength(caption) > 950:
        fail(video, "the caption is too wide for the house caption line")

    scene = script.get("scene")
    if not isinstance(scene, dict):
        fail(video, "scene is required")
    extra = set(scene) - SCENE_KEYS
    if extra:
        fail(video, f"scene has {', '.join(sorted(extra))}; only {', '.join(sorted(SCENE_KEYS))} are allowed")
    if scene.get("screen", "editor") != "editor":
        fail(video, "the house format films the editor page (scene.screen: editor)")
    notes = scene.get("notes")
    if not isinstance(notes, list) or not notes:
        fail(video, "scene.notes needs the sample notes")
    for index, note in enumerate(notes):
        if not isinstance(note, dict) or not note.get("title") or not isinstance(note.get("body"), str):
            fail(video, f"note {index} needs a title and body")
        extra = set(note) - NOTE_KEYS
        if extra:
            fail(video, f"note {index} has {', '.join(sorted(extra))}")
    if "active" in scene and (not isinstance(scene["active"], int) or not 0 <= scene["active"] < len(notes)):
        fail(video, "scene.active must point at one of the notes")
    if "lead" in scene and (not isinstance(scene["lead"], int) or not 0 <= scene["lead"] <= 6):
        fail(video, "scene.lead must be the number of blank lines above the writing (0 to 6)")

    pointer = script.get("pointer")
    if pointer is not None:
        if not isinstance(pointer, dict) or set(pointer) - POINTER_KEYS:
            fail(video, "pointer only has a start position, like {\"start\": [x, y]}")
        start = pointer.get("start")
        if not (isinstance(start, list) and len(start) == 2 and all(isinstance(v, (int, float)) for v in start)):
            fail(video, "pointer.start must be [x, y] in window points")

    actions = script.get("actions")
    if not isinstance(actions, list) or not actions:
        fail(video, "actions needs the one action, timed within the 8 seconds")
    for index, action in enumerate(actions):
        if not isinstance(action, dict) or "type" not in action:
            fail(video, f"action {index} needs a type")
        kind = action["type"]
        if kind not in ACTION_KEYS:
            fail(video, f"action {index}: unknown type {kind!r}")
        extra = set(action) - ACTION_KEYS[kind]
        if extra:
            fail(video, f"action {index} ({kind}) has {', '.join(sorted(extra))}")
        if "at" not in action or not isinstance(action["at"], (int, float)):
            fail(video, f"action {index} ({kind}) needs a time in at")
        at = float(action["at"])
        if not 0.0 <= at <= ACTION_MAX:
            fail(video, f"action {index} ({kind}) at {at}s does not fit the 8s house format (actions must be between 0 and {ACTION_MAX}s)")
        if kind in ("move", "click", "type", "key", "menu") and at < OPENING_MIN - 1e-9:
            fail(video, f"action {index} ({kind}) at {at}s starts inside the still opening beat (keep {OPENING_MIN}s free)")
        if kind == "move":
            to = action.get("to")
            if not (isinstance(to, list) and len(to) == 2 and all(isinstance(v, (int, float)) for v in to)):
                fail(video, f"action {index} (move) needs to: [x, y]")
            dur = float(action.get("dur", 0.7))
            if dur <= 0 or at + dur > ACTION_MAX:
                fail(video, f"action {index} (move) runs past {ACTION_MAX}s; the hold needs its two seconds")
        if kind == "type":
            if not isinstance(action.get("text"), str) or not action["text"]:
                fail(video, f"action {index} (type) needs text")
            every = float(action.get("every", 0.08))
            jitter = float(action.get("jitter", 0.35))
            if every <= 0 or not 0 <= jitter < 1:
                fail(video, f"action {index} (type) has an invalid every or jitter")
        if kind == "key" and not isinstance(action.get("key"), str):
            fail(video, f"action {index} (key) needs a key such as Enter or cmd+k")
        if kind == "menu" and not isinstance(action.get("menu"), str):
            fail(video, f"action {index} (menu) needs a menu id such as file-finish")
        if kind == "pause":
            dur = float(action.get("dur", 0))
            if dur < 0 or at + dur > DURATION:
                fail(video, f"action {index} (pause) runs past the 8 seconds")

    poster_at = float(script.get("poster_at", 7.0))
    if not 0.5 <= poster_at < DURATION:
        fail(video, "poster_at must fall inside the 8-second film")
    if not actions:
        fail(video, "a film needs one action")


@dataclass
class PointerMove:
    start: float
    end: float
    begin: tuple[float, float]
    finish: tuple[float, float]


@dataclass
class PointerPress:
    start: float
    end: float


@dataclass
class Timeline:
    events: list[dict] = field(default_factory=list)
    moves: list[PointerMove] = field(default_factory=list)
    presses: list[PointerPress] = field(default_factory=list)
    initial: tuple[float, float] = (0.0, 0.0)
    end: float = DURATION

    def pointer_at(self, t: float) -> tuple[float, float]:
        pos = self.initial
        for move in self.moves:
            if t >= move.end:
                pos = move.finish
            elif t > move.start:
                f = smoothstep((t - move.start) / max(move.end - move.start, 1e-9))
                return (lerp(move.begin[0], move.finish[0], f), lerp(move.begin[1], move.finish[1], f))
        return pos

    def pressing(self, t: float) -> bool:
        return any(p.start <= t < p.end for p in self.presses)


def parse_chord(chord: str) -> tuple[str, dict]:
    parts = [p.strip() for p in chord.split("+") if p.strip()]
    if not parts:
        raise ValueError("empty key name")
    mods: dict[str, bool] = {}
    for part in parts[:-1]:
        key = {
            "cmd": "cmd", "command": "cmd", "ctrl": "ctrl", "control": "ctrl",
            "alt": "alt", "opt": "alt", "option": "alt", "shift": "shift",
        }.get(part.lower())
        if not key:
            raise ValueError(f"unknown modifier {part!r} in {chord!r}")
        mods[key] = True
    return parts[-1], mods


def typing_times(at: float, text: str, every: float, jitter: float, seed: str) -> list[tuple[float, str]]:
    """Natural, repeatable typing: a little jitter, small breaths after punctuation."""
    rng = random.Random(int(hashlib.sha256(seed.encode("utf-8")).hexdigest()[:12], 16))
    out: list[tuple[float, str]] = []
    t = at
    previous = ""
    for index, ch in enumerate(text):
        if index:
            scale = rng.uniform(1.0 - jitter, 1.0 + jitter) if jitter > 0 else 1.0
            delay = max(0.03, every * scale)
            if previous in ".!?":
                delay += 0.11
            elif previous in ",;:":
                delay += 0.05
            elif previous == " ":
                delay += 0.012
            if ch.isupper():
                delay += 0.008
            t += delay
        out.append((t, ch))
        previous = ch
    return out


def compile_script(script: dict, video: Video) -> Timeline:
    validate(video, script)
    actions = sorted(script.get("actions", []), key=lambda a: float(a["at"]))
    start = script.get("pointer", {}).get("start", [WINDOW[0] + 50.0, WINDOW[1] + 50.0])
    timeline = Timeline(initial=(float(start[0]), float(start[1])))
    timeline.events.append({"t": 0.0, "type": "move", "x": timeline.initial[0], "y": timeline.initial[1]})
    typing_cursor = 0.0

    for action in actions:
        at = float(action["at"])
        kind = action["type"]
        if kind in ("move", "click", "type", "key", "menu") and at < typing_cursor - 1e-6:
            fail(video, f"{kind} at {at:.2f}s overlaps typing that ends at {typing_cursor:.2f}s")
        if kind == "move":
            to = action["to"]
            dur = float(action.get("dur", 0.7))
            if at + dur > ACTION_MAX + 1e-6:
                fail(video, f"move at {at:.2f}s runs past {ACTION_MAX}s; the hold needs its two seconds")
            if timeline.moves and at < timeline.moves[-1].end - 1e-6:
                fail(video, "pointer moves overlap; leave time between them")
            begin = timeline.pointer_at(at)
            finish = (float(to[0]), float(to[1]))
            timeline.moves.append(PointerMove(at, at + dur, begin, finish))
            steps = max(2, math.ceil(dur * 120))
            timeline.events.append({"t": at, "type": "move", "x": begin[0], "y": begin[1]})
            for step in range(1, steps + 1):
                f = step / steps
                e = smoothstep(f)
                timeline.events.append(
                    {"t": at + dur * f, "type": "move", "x": lerp(begin[0], finish[0], e), "y": lerp(begin[1], finish[1], e)}
                )
        elif kind == "click":
            x, y = timeline.pointer_at(at)
            hold = float(action.get("hold", 0.07))
            if at + hold > ACTION_MAX + 1e-6:
                fail(video, f"click at {at:.2f}s runs past {ACTION_MAX}s")
            timeline.events.append({"t": at, "type": "down", "x": x, "y": y})
            timeline.events.append({"t": at + hold, "type": "up", "x": x, "y": y})
            timeline.presses.append(PointerPress(at, at + hold))
        elif kind == "type":
            text = action["text"]
            every = float(action.get("every", 0.08))
            jitter = float(action.get("jitter", 0.35))
            seed = f"{video.name}:{at:.3f}:{text}"
            points = typing_times(at, text, every, jitter, seed)
            if points and points[-1][0] > ACTION_MAX + 1e-6:
                fail(video, f'typing "{text}" ends at {points[-1][0]:.2f}s, past {ACTION_MAX}s; shorten it or start earlier')
            for t, ch in points:
                if ch == "\n":
                    timeline.events.append({"t": t, "type": "key", "name": "Enter"})
                else:
                    timeline.events.append({"t": t, "type": "type", "text": ch})
            typing_cursor = points[-1][0] if points else at
        elif kind == "key":
            name, mods = parse_chord(action["key"])
            event = {"t": at, "type": "key", "name": name}
            event.update(mods)
            timeline.events.append(event)
        elif kind == "menu":
            timeline.events.append({"t": at, "type": "menu", "menu": action["menu"]})
        elif kind == "pause":
            pass
    timeline.events.sort(key=lambda e: float(e["t"]))
    return timeline


def find_binary(explicit: str | None) -> Path:
    if explicit:
        path = Path(explicit)
        if not path.exists():
            sys.exit(f"changelog-videos: no binary at {path}")
        return path
    env = os.environ.get("MATILDE_RUNE_BIN")
    if env:
        path = Path(env)
        if path.exists():
            return path
        sys.exit(f"changelog-videos: MATILDE_RUNE_BIN={path} does not exist")
    for candidate in (ROOT / "apps/rune/target/debug/matilde-rune", ROOT / "apps/rune/target/release/matilde-rune"):
        if candidate.exists():
            return candidate
    sys.exit(
        "changelog-videos: build Matilde Beta first:\n"
        '  export PATH="$HOME/.cargo/bin:$PATH"\n'
        "  cd apps/rune && cargo build --locked"
    )


def make_pointer() -> dict[str, object]:
    """A quiet macOS arrow: olive ink with a light rim and a soft shadow, 26 points tall."""
    points = [(0, 0), (0, 17.0), (4.1, 13.3), (6.9, 19.8), (9.6, 18.5), (6.8, 12.0), (11.8, 12.0)]
    pad = 4
    w, h = 20 + pad * 2, 25 + pad * 2
    ss = 4

    def one(pressed: bool) -> Image.Image:
        hi = Image.new("RGBA", (w * ss, h * ss), (0, 0, 0, 0))
        k = ss
        scaled = [((x + pad) * k, (y + pad + 1.2) * k) for x, y in points]
        shadow = Image.new("L", hi.size, 0)
        ImageDraw.Draw(shadow).polygon(scaled, fill=118)
        shadow = shadow.filter(ImageFilter.GaussianBlur(radius=1.0 * k))
        layer = Image.new("RGBA", hi.size, (20, 18, 15, 0))
        layer.putalpha(shadow)
        hi.alpha_composite(layer)
        body = Image.new("RGBA", hi.size, (0, 0, 0, 0))
        d = ImageDraw.Draw(body)
        d.polygon(scaled, fill=INK + (235,))
        d.line(scaled + [scaled[0]], fill=(253, 251, 246, 240), width=max(1, int(1.3 * k)), joint="curve")
        hi.alpha_composite(body)
        out = hi.resize((w, h), Image.Resampling.LANCZOS)
        if pressed:
            smaller = out.resize((int(w * 0.92), int(h * 0.92)), Image.Resampling.LANCZOS)
            canvas = Image.new("RGBA", out.size, (0, 0, 0, 0))
            canvas.alpha_composite(smaller, ((w - smaller.width) // 2 + 1, (h - smaller.height) // 2 + 1))
            return canvas
        return out

    return {"normal": one(False), "pressed": one(True), "pad": pad}


def wordmark_overlay() -> Image.Image:
    layer = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
    font = ImageFont.truetype(str(CAPTION_FONT.parent / "Newsreader.ttf"), WORDMARK_SIZE)
    draw = ImageDraw.Draw(layer)
    # Letter-spaced by hand so the wordmark stays small and unhurried.
    widths = [font.getlength(ch) for ch in WORDMARK]
    total = sum(widths) + WORDMARK_TRACK * (len(WORDMARK) - 1)
    x = (SIZE - total) / 2
    fill = MUTED + (200,)
    for ch, width in zip(WORDMARK, widths):
        draw.text((x, WORDMARK_Y), ch, font=font, fill=fill, anchor="lm")
        x += width + WORDMARK_TRACK
    return layer


def caption_overlay(caption: str) -> Image.Image:
    layer = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
    font = ImageFont.truetype(str(CAPTION_FONT), CAPTION_SIZE)
    draw = ImageDraw.Draw(layer)
    draw.text((SIZE / 2, CAPTION_Y), caption, font=font, fill=INK + (255,), anchor="mm")
    return layer


def overlay_static(caption_layer: Image.Image, wordmark: Image.Image) -> Image.Image:
    layer = caption_layer.copy()
    layer.alpha_composite(wordmark)
    return layer


def window_to_film(x: float, y: float) -> tuple[float, float]:
    vx, vy, side, _ = VIEW
    return ((x - vx) * SIZE / side, (y - vy) * SIZE / side)


def base_frame(raw_frame: Path, timeline: Timeline, t: float, pointer: dict) -> Image.Image:
    """The app page cropped to the house square, with the quiet pointer; no caption or wordmark."""
    vx, vy, side, _ = VIEW
    raw = Image.open(raw_frame).convert("RGB")
    left, top, span = vx * RAW_SCALE, vy * RAW_SCALE, side * RAW_SCALE
    frame = raw.crop((left, top, left + span, top + span)).resize((SIZE, SIZE), Image.Resampling.LANCZOS)
    frame = frame.convert("RGBA")
    px, py = window_to_film(*timeline.pointer_at(t))
    sprite = pointer["pressed"] if timeline.pressing(t) else pointer["normal"]
    pad = pointer["pad"]
    # Off the paper (outside the crop) the sprite simply falls outside the frame.
    frame.alpha_composite(sprite, (int(round(px - pad)), int(round(py - pad))))
    return frame


def finish_frame(base: Image.Image, static_overlay: Image.Image) -> Image.Image:
    frame = base.copy()
    frame.alpha_composite(static_overlay)
    return frame.convert("RGB")


def compose_frame(
    raw_frame: Path,
    timeline: Timeline,
    t: float,
    pointer: dict,
    static_overlay: Image.Image,
) -> Image.Image:
    return finish_frame(base_frame(raw_frame, timeline, t, pointer), static_overlay)


def ink_bounds(frame: Image.Image) -> tuple[int, int, int, int]:
    """The box of writing, seal, links and menus on the paper; the paper itself and the pointer are light."""
    gray = frame.convert("L").point(lambda v: 255 if v < 210 else 0)
    box = gray.getbbox()
    if box is None:
        raise SystemExit("changelog-videos: the film frame has no visible subject")
    return box


def check_composition(frames: list[Path], timeline: Timeline, pointer: dict) -> None:
    """Enforce the house composition: a still page, a generous top margin and a centred subject."""
    dissolve_frame = int(round((DURATION - LOOP_DISSOLVE) * FPS))
    hold_index = max(0, dissolve_frame - 1)
    samples = sorted(set([0, hold_index] + list(range(0, dissolve_frame, 8))))
    tops: list[tuple[int, int]] = []
    for index in samples:
        frame = base_frame(frames[index], timeline, index / FPS, pointer)
        _, y0, _, _ = ink_bounds(frame)
        tops.append((index, y0))
    low = min(y for _, y in tops)
    high = max(y for _, y in tops)
    if low < MIN_SIDE_MARGIN:
        raise SystemExit(
            f"changelog-videos: frame {tops[0][0]} has its first ink {low}px from the top, inside the "
            f"{MIN_SIDE_MARGIN}px side margin; the house format wants a top margin at least that large"
        )
    if high - low > 2:
        raise SystemExit(
            f"changelog-videos: the page moves during the film (first ink from {low}px to {high}px); "
            "keep the page still (shorten the sample or reduce the action)"
        )
    # Side margins are measured on the settled opening and hold frames; a seal held above the page
    # may lean a few pixels wider for a moment while it falls.
    hold = base_frame(frames[hold_index], timeline, hold_index / FPS, pointer)
    opening = base_frame(frames[0], timeline, 0.0, pointer)
    for label, frame in (("opening", opening), ("hold", hold)):
        x0, _, x1, _ = ink_bounds(frame)
        if x0 < MIN_SIDE_MARGIN - 2:
            raise SystemExit(
                f"changelog-videos: the {label} writing reaches {x0}px from the left, inside the {MIN_SIDE_MARGIN}px side margin"
            )
        if x1 > SIZE - MIN_SIDE_MARGIN + 2:
            raise SystemExit(
                f"changelog-videos: the {label} writing reaches {SIZE - x1}px from the right, inside the {MIN_SIDE_MARGIN}px side margin"
            )
    _, y0, _, y1 = ink_bounds(hold)
    if y1 > SPACE_ABOVE_CAPTION:
        raise SystemExit(
            f"changelog-videos: the subject ends at {y1}px, under the caption area (keep it above {SPACE_ABOVE_CAPTION}px)"
        )
    centre = (y0 + y1) / 2
    middle = SPACE_ABOVE_CAPTION / 2
    if abs(centre - middle) > 0.18 * SPACE_ABOVE_CAPTION:
        side = "high" if centre < middle else "low"
        raise SystemExit(
            f"changelog-videos: the subject sits too {side} above the caption "
            f"(its centre is {centre:.0f}px; aim near {middle:.0f}px using scene.lead or a shorter sample)"
        )


def render_run(binary: Path, video: Video, script: dict, timeline: Timeline, frames_dir: Path) -> list[Path]:
    scene = dict(script.get("scene", {}))
    scene["theme"] = "light"
    state_path = frames_dir.parent / f"{video.name}.state.json"
    state_path.write_text(json.dumps(scene), encoding="utf-8")
    rune_script = frames_dir.parent / f"{video.name}.rune.json"
    rune_script.write_text(json.dumps({"events": timeline.events}, indent=1), encoding="utf-8")
    frames_dir.mkdir(parents=True, exist_ok=True)
    env = os.environ.copy()
    env.update(
        {
            "MATILDE_FILM_STATE": str(state_path),
            "MATILDE_FILM_NOW": str(parse_now(script.get("now"))),
            "RUNE_CPU_FIRST": "off",
            "RUNE_HEADLESS": "1",
            "TZ": "UTC",
        }
    )
    command = [
        str(binary),
        "--scene", "film",
        "--script", str(rune_script),
        "--size", f"{WINDOW[0]}x{WINDOW[1]}",
        "--scale", str(RAW_SCALE),
        "--fps", str(FPS),
        "--frames", str(FRAMES),
        "--out", str(frames_dir),
    ]
    result = subprocess.run(command, env=env, text=True, capture_output=True)
    if result.returncode != 0:
        sys.stderr.write(result.stdout[-2000:])
        sys.stderr.write(result.stderr[-4000:])
        raise SystemExit(f"changelog-videos: matilde-rune failed for {video.name}")
    produced = sorted(frames_dir.glob("frame_*.png"))
    if len(produced) != FRAMES:
        raise SystemExit(f"changelog-videos: expected {FRAMES} frames for {video.name}, got {len(produced)}")
    return produced


def encode(frames: list[Path], video: Video, script: dict, timeline: Timeline, destination: Path) -> None:
    pointer = make_pointer()
    static = overlay_static(caption_overlay(script["caption"]), wordmark_overlay())
    check_composition(frames, timeline, pointer)
    destination.parent.mkdir(parents=True, exist_ok=True)
    poster_path = destination.with_name("poster.png")
    poster_index = min(FRAMES - 1, max(0, int(round(float(script.get("poster_at", 7.0)) * FPS))))
    dissolve_start = DURATION - LOOP_DISSOLVE
    opening = None
    tmp_video = destination.with_suffix(".tmp.mp4")
    command = [
        "ffmpeg", "-y", "-hide_banner", "-loglevel", "error",
        "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", f"{SIZE}x{SIZE}", "-r", str(FPS), "-i", "-",
        "-an", "-c:v", "libx264", "-preset", "slow", "-crf", "21",
        "-pix_fmt", "yuv420p", "-profile:v", "high", "-level", "4.0",
        "-threads", "1", "-map_metadata", "-1",
        "-fflags", "+bitexact", "-flags:v", "+bitexact",
        "-movflags", "+faststart", str(tmp_video),
    ]
    ffmpeg = subprocess.Popen(command, stdin=subprocess.PIPE, stderr=subprocess.PIPE)
    try:
        for index, frame_path in enumerate(frames):
            t = index / FPS
            base = base_frame(frame_path, timeline, t, pointer)
            if t >= dissolve_start - 1e-9:
                if opening is None:
                    opening = base_frame(frames[0], timeline, 0.0, pointer)
                p = smoothstep((t - dissolve_start) / max(LOOP_DISSOLVE - 1 / FPS, 1e-9))
                base = Image.blend(base, opening, min(1.0, max(0.0, p)))
            frame = finish_frame(base, static)
            ffmpeg.stdin.write(frame.tobytes())
            if index == poster_index:
                # A palette PNG keeps the poster small without touching its quiet colours.
                frame.quantize(colors=256, method=Image.Quantize.FASTOCTREE, dither=Image.Dither.NONE).save(
                    poster_path, optimize=True
                )
        ffmpeg.stdin.close()
        error = ffmpeg.stderr.read().decode("utf-8", "replace")
        code = ffmpeg.wait()
        if code != 0:
            raise SystemExit(f"changelog-videos: ffmpeg failed for {video.name}:\n{error}")
    except BrokenPipeError:
        error = ffmpeg.stderr.read().decode("utf-8", "replace")
        ffmpeg.wait()
        raise SystemExit(f"changelog-videos: ffmpeg stopped for {video.name}:\n{error}")
    size = tmp_video.stat().st_size
    if size > MAX_BYTES:
        tmp_video.unlink(missing_ok=True)
        raise SystemExit(
            f"changelog-videos: {video.name} is {size / 1024 / 1024:.2f} MB, over the 2 MB house budget; "
            "the film did not finish"
        )
    tmp_video.replace(destination)
    poster_size = poster_path.stat().st_size
    print(f"  wrote {destination.relative_to(ROOT)} ({size / 1024:.0f} KB) and poster.png ({poster_size / 1024:.0f} KB)")


def render_stills(
    binary: Path, video: Video, script: dict, timeline: Timeline, times: list[float], out_dir: Path
) -> None:
    """Render a few frames without encoding the whole film (for checking a frame while tuning)."""
    out_dir.mkdir(parents=True, exist_ok=True)
    max_frames = min(FRAMES, max(1, int(round(max(times) * FPS)) + 1))
    tmp = Path(tempfile.mkdtemp(prefix=f"matilde-film-still-{video.name}-"))
    try:
        frames_dir = tmp / "frames"
        scene = dict(script.get("scene", {}))
        scene["theme"] = "light"
        state_path = tmp / "state.json"
        state_path.write_text(json.dumps(scene), encoding="utf-8")
        rune_script = tmp / "script.json"
        rune_script.write_text(json.dumps({"events": timeline.events}, indent=1), encoding="utf-8")
        env = os.environ.copy()
        env.update(
            {
                "MATILDE_FILM_STATE": str(state_path),
                "MATILDE_FILM_NOW": str(parse_now(script.get("now"))),
                "RUNE_CPU_FIRST": "off",
                "RUNE_HEADLESS": "1",
                "TZ": "UTC",
            }
        )
        command = [
            str(binary), "--scene", "film", "--script", str(rune_script),
            "--size", f"{WINDOW[0]}x{WINDOW[1]}", "--scale", str(RAW_SCALE),
            "--fps", str(FPS), "--frames", str(max_frames), "--out", str(frames_dir),
        ]
        result = subprocess.run(command, env=env, text=True, capture_output=True)
        if result.returncode != 0:
            sys.stderr.write(result.stderr[-4000:])
            raise SystemExit(f"changelog-videos: still render failed for {video.name}")
        produced = sorted(frames_dir.glob("frame_*.png"))
        pointer = make_pointer()
        static = overlay_static(caption_overlay(script["caption"]), wordmark_overlay())
        dissolve_start = DURATION - LOOP_DISSOLVE
        for t in times:
            index = min(len(produced) - 1, max(0, int(round(t * FPS))))
            base = base_frame(produced[index], timeline, t, pointer)
            if t >= dissolve_start - 1e-9:
                opening = base_frame(produced[0], timeline, 0.0, pointer)
                p = smoothstep((t - dissolve_start) / max(LOOP_DISSOLVE - 1 / FPS, 1e-9))
                base = Image.blend(base, opening, min(1.0, max(0.0, p)))
            frame = finish_frame(base, static)
            path = out_dir / f"{video.version}-{video.name}-{t:.2f}.png"
            frame.save(path)
            print(f"  still {path}")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


def render(video: Video, binary: Path, stills: list[float] | None, keep_frames: bool) -> None:
    try:
        script = json.loads(video.path.read_text(encoding="utf-8"))
        timeline = compile_script(script, video)
    except ScriptError as error:
        raise SystemExit(f"changelog-videos: {error}")
    if stills is not None:
        render_stills(binary, video, script, timeline, stills, Path(tempfile.gettempdir()) / "changelog-videos-stills")
        return
    print(f"{video.version}/{video.name}  {DURATION:.1f}s  {SIZE}x{SIZE}", flush=True)
    tmp = Path(tempfile.mkdtemp(prefix=f"matilde-film-{video.name}-"))
    try:
        frames = render_run(binary, video, script, timeline, tmp / "frames")
        encode(frames, video, script, timeline, video.output_dir() / "film.mp4")
    finally:
        if keep_frames:
            print(f"  frames kept in {tmp}")
        else:
            shutil.rmtree(tmp, ignore_errors=True)


def main() -> None:
    parser = argparse.ArgumentParser(description="Render Matilde changelog films in the fixed house format.")
    parser.add_argument("name", nargs="?", help="film name (without .video.json), e.g. note-links")
    parser.add_argument("--version", "-v", help="render every film of a version, e.g. 0.1.4")
    parser.add_argument("--list", action="store_true", help="list the available video scripts")
    parser.add_argument("--bin", help="path to matilde-rune (default: target/debug or target/release)")
    parser.add_argument("--stills", help="write a few PNG stills at these times (comma separated) to the temp dir")
    parser.add_argument("--keep-frames", action="store_true", help="keep Rune's raw frames in the temp directory")
    args = parser.parse_args()

    videos = find_videos()
    if args.list:
        for v in videos:
            print(f"{v.version}  {v.name}  ({v.kind})  {v.path.relative_to(ROOT)}")
        return
    if not args.version and not args.name:
        parser.error("name a film, pass --version, or use --list")
    selected = select(videos, args.version, args.name)
    if not selected:
        hint = f"no video script for version {args.version}" if args.version else f"no video named {args.name}"
        print(f"changelog-videos: {hint}", file=sys.stderr)
        sys.exit(1)
    if args.name and len(selected) > 1:
        print(f"changelog-videos: {args.name} exists in more than one version; use --version", file=sys.stderr)
        sys.exit(1)
    binary = find_binary(args.bin)
    stills = None
    if args.stills:
        stills = [float(value) for value in args.stills.split(",") if value.strip()]
    for video in selected:
        render(video, binary, stills, args.keep_frames)


if __name__ == "__main__":
    main()
