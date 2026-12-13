// Share lyrics as an image (Android's lyrics share drawer, as a desktop dialog): the card's preview
// on the left; on the right which lines go on it (up to six; shift-click picks a run), its
// background, alignment and shape; then Copy image, Save… and, on macOS, Share…. Opened from a
// right-click on a lyric line or from Lyrics options. The preview and the exported PNG are drawn by
// the same code (lib/lyrics-card.ts), the export at 1080 pixels wide.
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { TrackSummary } from "@core/api";
import type { ShareImageAction } from "@shared/bridge-types";
import { t } from "@shared/strings";
import { ARTWORK_SIZES } from "@shared/constants";
import { useApp } from "../store/app";
import { bridge } from "../core/bridge";
import { showToast } from "../lib/ui-toast";
import { resolveArtwork } from "./Artwork";
import { Icon } from "./Icon";
import { extrapolate } from "../store/position";
import { activeLineIndex, mapLyrics, type AmllLine } from "../lib/lyrics-map";
import {
  DEFAULT_CARD_STYLE, FALLBACK_CARD_FONTS, MAX_CARD_LINES, cardFileName, cardHeight, cardLines, drawLyricsCard, extendCardLines, initialCardLines, loadCardArt, loadCardFonts, pickableLines, renderCardPng, toggleCardLine,
  type CardArt, type CardFonts, type CardLine, type CardStyle,
} from "../lib/lyrics-card";

/** The preview's box: a square card fills its width, a tall one its height. */
const PREVIEW_W = 340;
const PREVIEW_H = 460;

/**
 * Open the card for the song playing. From a lyric line's menu, [from] names the song it was
 * opened on, the lyrics view's lines and the line: nothing opens when the song has changed since.
 * Without it the card starts on the line being sung (or the first, for unsynced lyrics).
 */
export function openLyricsCard(from?: { trackId: string; lines: readonly AmllLine[]; line: number }): void {
  const s = useApp.getState();
  const now = s.nowPlaying;
  const lyrics = s.lyrics && now && s.lyrics.trackId === now.track.id ? s.lyrics.lyrics : undefined;
  if (!now || !lyrics || (from && from.trackId !== now.track.id)) return;
  let lines: readonly AmllLine[];
  let at: number;
  if (from) {
    lines = from.lines;
    at = from.line;
  } else {
    const mapped = mapLyrics(lyrics);
    lines = mapped.lines;
    // Unsynced lines only have placeholder times: start at the top.
    at = mapped.synced ? Math.max(0, activeLineIndex(mapped.lines, extrapolate(s.transport.position, Date.now(), s.connection.clockOffsetMs))) : 0;
  }
  const card = cardLines(lines);
  const selected = initialCardLines(card, at);
  if (!selected.length) return;
  s.openDialog({ kind: "lyricsCard", track: now.track, lines: card, selected });
}

export function LyricsCardDialog({ track, lines, selected: initial }: { track: TrackSummary; lines: CardLine[]; selected: number[] }) {
  const close = useApp((s) => s.closeDialog);
  const mac = useApp((s) => s.meta?.platform === "macOs");
  const [selected, setSelected] = useState(initial);
  const [style, setStyle] = useState<CardStyle>(DEFAULT_CARD_STYLE);
  const [art, setArt] = useState<CardArt | undefined>(undefined);
  const [fonts, setFonts] = useState<CardFonts | undefined>(undefined);
  const [busy, setBusy] = useState(false);
  const anchor = useRef(initial[0] ?? 0);
  const pickable = useMemo(() => pickableLines(lines), [lines]);
  const chosen = useMemo(() => selected.map((i) => lines[i]).filter((l): l is CardLine => !!l), [lines, selected]);

  useEffect(() => {
    let alive = true;
    // A cover or a face that fails to load still leaves a card: the plain ground and the fallback faces.
    const art = resolveArtwork(track.coverArt, ARTWORK_SIZES.grid).then((url) => loadCardArt(url, track.coverArt)).catch(() => loadCardArt(undefined, track.coverArt));
    const fonts = loadCardFonts().catch((): CardFonts => FALLBACK_CARD_FONTS);
    void Promise.all([art, fonts]).then(([a, f]) => {
      if (!alive) return;
      setArt(a);
      setFonts(f);
    });
    return () => {
      alive = false;
    };
  }, [track.coverArt]);

  const canvas = useRef<HTMLCanvasElement>(null);
  const cssW = style.shape === "tall" ? Math.round((PREVIEW_H * 9) / 16) : PREVIEW_W;
  const cssH = cardHeight(style.shape, cssW);
  useLayoutEffect(() => {
    const c = canvas.current;
    const ctx = c?.getContext("2d");
    if (!c || !ctx || !art || !fonts) return;
    const dpr = window.devicePixelRatio || 1;
    c.width = Math.round(cssW * dpr);
    c.height = Math.round(cssH * dpr);
    drawLyricsCard(ctx, c.width, c.height, { title: track.title, artist: track.artist, lines: chosen, style, art, fonts });
  }, [art, fonts, chosen, style, cssW, cssH, track.title, track.artist]);

  // The list opens on the first chosen line (its own scroll only, not the dialog's).
  const list = useRef<HTMLUListElement>(null);
  useLayoutEffect(() => {
    const ul = list.current;
    const li = ul?.querySelector<HTMLElement>(`[data-line="${initial[0]}"]`);
    // (The list is positioned, so a row's offsetTop is from the list's top.)
    if (ul && li) ul.scrollTop = Math.max(0, li.offsetTop - ul.clientHeight / 3);
    // Once, on open.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const pick = (i: number, shift: boolean) => {
    // The anchor as it is now: the updater runs later, after it has moved to this line.
    const from = anchor.current;
    setSelected((cur) => (shift ? extendCardLines(cur, pickable, from, i) : toggleCardLine(cur, i)));
    anchor.current = i;
  };

  const run = async (action: ShareImageAction) => {
    if (busy || !art || !fonts) return;
    setBusy(true);
    try {
      const png = await renderCardPng({ title: track.title, artist: track.artist, lines: chosen, style, art, fonts });
      const result = await bridge().shareImage(png, cardFileName(track.title), action);
      if (result === "failed") showToast(t("lyricsCard.failed"));
      else if (result !== "cancelled") {
        close();
        if (result === "copied") showToast(t("lyricsCard.copied"));
        else if (result === "saved") showToast(t("lyricsCard.saved"));
      }
    } catch (err) {
      console.error("[lyrics card] export failed", err);
      showToast(t("lyricsCard.failed"));
    } finally {
      setBusy(false);
    }
  };

  const full = selected.length >= MAX_CARD_LINES;
  const ready = !!art && !!fonts;
  return (
    <>
      <h2 className="dialog-title" id="dialog-title">{t("lyricsCard.title")}</h2>
      <div className="lc-body">
        <div className="lc-stage" style={{ width: PREVIEW_W, height: PREVIEW_H }}>
          <canvas ref={canvas} className={`lc-card ${ready ? "" : "loading"}`} style={{ width: cssW, height: cssH }} role="img" aria-label={t("lyricsCard.preview", { lines: chosen.map((l) => l.text).join(" / ") })} data-testid="lyrics-card-preview" data-shape={style.shape} />
        </div>
        <div className="lc-options">
          <div className="lc-section">
            <span className="lc-label" id="lc-lines">{t("lyricsCard.lines", { count: MAX_CARD_LINES })}</span>
            <ul ref={list} className="lc-lines" aria-labelledby="lc-lines" aria-describedby="lc-lines-hint" data-testid="lyrics-card-lines">
              {pickable.map((i) => {
                const line = lines[i] as CardLine;
                const on = selected.includes(i);
                return (
                  <li key={i} data-line={i}>
                    <label className={`lc-line ${on ? "on" : ""} ${line.background ? "bg" : ""}`}>
                      <input type="checkbox" checked={on} disabled={!on && full} data-autofocus={i === initial[0] ? true : undefined} onChange={() => undefined} onClick={(e) => pick(i, e.shiftKey)} data-testid={`lyrics-card-line-${i}`} />
                      <span className="lc-line-text">{line.text}</span>
                    </label>
                  </li>
                );
              })}
            </ul>
            <span className="small muted" id="lc-lines-hint">{t("lyricsCard.linesHint")}</span>
          </div>
          <Choice label={t("lyricsCard.background")} value={style.background} onChange={(background) => setStyle({ ...style, background })} testId="lyrics-card-background"
            options={[["artwork", t("lyricsCard.backgroundArtwork")], ["colour", t("lyricsCard.backgroundColour")]]} />
          <Choice label={t("lyricsCard.align")} value={style.align} onChange={(align) => setStyle({ ...style, align })} testId="lyrics-card-align"
            options={[["start", t("lyricsCard.alignStart")], ["centre", t("lyricsCard.alignCentre")]]} />
          <Choice label={t("lyricsCard.shape")} value={style.shape} onChange={(shape) => setStyle({ ...style, shape })} testId="lyrics-card-shape"
            options={[["square", t("lyricsCard.shapeSquare")], ["tall", t("lyricsCard.shapeTall")]]} />
        </div>
      </div>
      <div className="buttons">
        <button type="button" className="btn" onClick={close} data-testid="lyrics-card-close">{t("misc.close")}</button>
        <span className="spacer" />
        <button type="button" className="btn" disabled={!ready} aria-busy={busy} onClick={() => void run("copy")} data-testid="lyrics-card-copy"><Icon name="copy" size={16} />{t("lyricsCard.copy")}</button>
        <button type="button" className={`btn ${mac ? "" : "primary"}`} disabled={!ready} aria-busy={busy} onClick={() => void run("save")} data-testid="lyrics-card-save"><Icon name="download" size={16} />{t("lyricsCard.save")}</button>
        {mac ? <button type="button" className="btn primary" disabled={!ready} aria-busy={busy} onClick={() => void run("share")} data-testid="lyrics-card-share"><Icon name="share" size={16} />{t("lyricsCard.share")}</button> : null}
      </div>
    </>
  );
}

/** A labelled connected button group (one choice of two or more). */
function Choice<T extends string>({ label, value, options, onChange, testId }: { label: string; value: T; options: [T, string][]; onChange: (v: T) => void; testId: string }) {
  return (
    <div className="lc-section">
      <span className="lc-label">{label}</span>
      <div className="seg-group" role="group" aria-label={label} data-testid={testId}>
        {options.map(([v, text]) => (
          <button key={v} type="button" className={`seg ${value === v ? "on" : ""}`} aria-pressed={value === v} onClick={() => onChange(v)} data-testid={`${testId}-${v}`}>
            {text}
          </button>
        ))}
      </div>
    </div>
  );
}
