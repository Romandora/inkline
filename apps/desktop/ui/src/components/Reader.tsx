import { useEffect, useMemo, useRef, useState } from 'react';

import type { NoteEdits } from '../App';
import {
  chapterUrl,
  listenToBridge,
  shortcutFromKey,
  tellFrame,
  type BridgeDirection,
  type BridgeEvent,
  type BridgeSelection,
  type Rect,
  type ShortcutAction,
} from '../bridge';
import type { Annotation, HighlightColor, ReaderSettings, SpineEntry } from '../types';

export type Jump =
  | { charOffset: number; highlightLength?: number }
  | { fragment: string }
  | { scrollRatio: number };

export type Selection = BridgeSelection;

const SAFE_BITMAP_DATA_RE = /^data:image\/(png|jpeg|jpg|gif|webp|avif);base64,/i;

/// Validates an image URL from the chapter frame before displaying it in the lightbox:
/// permits only this book's own `/raw/` protocol assets or safe bitmap data URLs.
export function isAllowedLightboxSrc(
  src: string,
  protocolOrigin: string,
  bookId: string,
): boolean {
  if (!src || /[\u0000-\u001f\u007f]/.test(src)) return false;
  if (SAFE_BITMAP_DATA_RE.test(src)) return true;
  if (!protocolOrigin || !bookId) return false;
  try {
    const parsed = new URL(src);
    const expected = new URL(protocolOrigin);
    if (
      parsed.protocol !== expected.protocol ||
      parsed.host !== expected.host ||
      parsed.username !== '' ||
      parsed.password !== '' ||
      parsed.search !== ''
    ) {
      return false;
    }
    const decodedPath = decodeURIComponent(parsed.pathname);
    if (decodedPath.includes('\\') || decodedPath.split('/').includes('..')) return false;
    const prefix = `/book/${bookId.toLowerCase()}/raw/`;
    return decodedPath.toLowerCase().startsWith(prefix);
  } catch {
    return false;
  }
}

interface ReaderProps {
  tab: {
    bookId: string;
    spineIndex: number;
    charOffset: number;
    scrollRatio: number;
    pending: Jump | null;
    restored: boolean;
  };
  spineEntry: SpineEntry | undefined;
  settings: ReaderSettings;
  protocolOrigin: string;
  annotations: Annotation[];
  noteEdits: NoteEdits;
  onProgress: (
    bookId: string,
    spineIndex: number,
    progress: { charOffset: number; scrollRatio: number; currentPage: number; totalPages: number },
  ) => void;
  onRestored: (bookId: string) => void;
  onChapterEdge: (direction: BridgeDirection) => void;
  onShortcut: (action: ShortcutAction) => void;
  onNavigateInternal: (href: string) => void;
  onExternal: (url: string) => void;
  onNotice: (message: string) => void;
  turnRef: React.MutableRefObject<{ turn: (direction: BridgeDirection) => void } | null>;
}

const COLORS: { value: HighlightColor; label: string }[] = [
  { value: 'amber', label: '琥珀' },
  { value: 'blue', label: '冷蓝' },
  { value: 'green', label: '青绿' },
  { value: 'rose', label: '绯红' },
  { value: 'slate', label: '灰岩' },
];

function placeNearRect(rect: Rect | null, frameRect: DOMRect, width: number, height: number): { left: number; top: number } {
  const anchorLeft = frameRect.left + (rect ? rect.left + rect.width / 2 : frameRect.width / 2);
  const anchorTop = frameRect.top + (rect ? rect.top : frameRect.height / 3);
  const anchorBottom = frameRect.top + (rect ? rect.bottom : frameRect.height / 3);

  const left = Math.max(12, Math.min(window.innerWidth - width - 12, Math.round(anchorLeft - width / 2)));
  const above = anchorTop - height - 10;
  const top = above >= 44 ? above : Math.min(window.innerHeight - height - 12, Math.round(anchorBottom + 10));
  return { left, top };
}

export function Reader({
  tab,
  spineEntry,
  settings,
  protocolOrigin,
  annotations,
  noteEdits,
  onProgress,
  onRestored,
  onChapterEdge,
  onShortcut,
  onNavigateInternal,
  onExternal,
  onNotice,
  turnRef,
}: ReaderProps) {
  const frameRef = useRef<HTMLIFrameElement | null>(null);
  const readyRef = useRef(false);

  // Refs for latest values inside the bridge event listener without re-binding iframe load.
  const latestRef = useRef({
    settings,
    annotations,
    pending: tab.pending,
    charOffset: tab.charOffset,
    scrollRatio: tab.scrollRatio,
    restored: tab.restored,
    spineIndex: tab.spineIndex,
    bookId: tab.bookId,
    onProgress,
    onRestored,
    onChapterEdge,
    onShortcut,
    onNavigateInternal,
    onExternal,
  });
  latestRef.current = {
    settings,
    annotations,
    pending: tab.pending,
    charOffset: tab.charOffset,
    scrollRatio: tab.scrollRatio,
    restored: tab.restored,
    spineIndex: tab.spineIndex,
    bookId: tab.bookId,
    onProgress,
    onRestored,
    onChapterEdge,
    onShortcut,
    onNavigateInternal,
    onExternal,
  };

  const [selection, setSelection] = useState<Selection | null>(null);
  const [draftingNote, setDraftingNote] = useState(false);
  const [draftColor, setDraftColor] = useState<HighlightColor>('amber');
  const [draftText, setDraftText] = useState('');
  const [activeAnnotation, setActiveAnnotation] = useState<{
    item: Annotation;
    left: number;
    top: number;
    color: HighlightColor;
    note: string;
  } | null>(null);
  const [lightbox, setLightbox] = useState<{
    src: string;
    alt: string;
    scale: number;
    tx: number;
    ty: number;
  } | null>(null);
  const [footnote, setFootnote] = useState<{
    label: string;
    text: string;
    href: string;
    left: number;
    top: number;
  } | null>(null);
  const lightboxRef = useRef<HTMLDivElement | null>(null);
  const dragRef = useRef<{ startX: number; startY: number; origTx: number; origTy: number } | null>(null);

  // Chapter src changes ONLY when switching chapter (never on live settings/annotations edits).
  const src = useMemo(() => {
    if (!spineEntry || !protocolOrigin) return null;
    return chapterUrl(protocolOrigin, tab.bookId, spineEntry.href, tab.spineIndex, settings.layout_mode);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [protocolOrigin, tab.bookId, tab.spineIndex, spineEntry?.href]);

  // Reset ready flag and transient overlays whenever a new chapter starts loading.
  useEffect(() => {
    readyRef.current = false;
    setSelection(null);
    setDraftingNote(false);
    setActiveAnnotation(null);
    setFootnote(null);
    setLightbox(null);
  }, [src]);

  const lightboxOpen = lightbox !== null;

  useEffect(() => {
    if (lightboxOpen) {
      lightboxRef.current?.focus();
    }
  }, [lightboxOpen]);

  // Close footnote preview when Escape is pressed while host window or popover holds focus.
  useEffect(() => {
    if (!footnote) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        setFootnote(null);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [footnote]);

  // Expose keyboard page turn to the shell.
  useEffect(() => {
    turnRef.current = {
      turn: (direction) => {
        const frame = frameRef.current;
        if (frame && readyRef.current) {
          tellFrame.turnPage(frame, protocolOrigin, direction);
        } else {
          onChapterEdge(direction);
        }
      },
    };
    return () => {
      turnRef.current = null;
    };
  }, [protocolOrigin, onChapterEdge, turnRef]);

  // Listen to messages from this chapter frame only.
  useEffect(() => {
    const frame = frameRef.current;
    if (!frame || !protocolOrigin || !src) return;

    const handle = (event: BridgeEvent) => {
      const state = latestRef.current;
      if ('bookId' in event && event.bookId && event.bookId !== state.bookId) return;
      if ('spineIndex' in event && typeof event.spineIndex === 'number' && event.spineIndex >= 0 && event.spineIndex !== state.spineIndex) {
        return;
      }

      switch (event.type) {
        case 'bridge:ready': {
          if (readyRef.current) break;
          readyRef.current = true;
          tellFrame.applySettings(frame, protocolOrigin, state.settings);
          tellFrame.renderAnnotations(frame, protocolOrigin, state.annotations);
          if (state.pending) {
            tellFrame.jumpTo(frame, protocolOrigin, state.pending);
          } else if (!state.restored) {
            if (state.charOffset > 0) {
              tellFrame.jumpTo(frame, protocolOrigin, { charOffset: state.charOffset });
            } else if (state.scrollRatio > 0) {
              tellFrame.jumpTo(frame, protocolOrigin, { scrollRatio: state.scrollRatio });
            }
          }
          state.onRestored(state.bookId);
          break;
        }
        case 'bridge:progress': {
          state.onProgress(state.bookId, state.spineIndex, {
            charOffset: event.charOffset,
            scrollRatio: event.scrollRatio,
            currentPage: event.currentPage,
            totalPages: event.totalPages,
          });
          break;
        }
        case 'bridge:selection': {
          setActiveAnnotation(null);
          setFootnote(null);
          setDraftingNote(false);
          setDraftText('');
          setSelection(event);
          break;
        }
        case 'bridge:selection-cleared': {
          setSelection(null);
          setDraftingNote(false);
          break;
        }
        case 'bridge:annotation-click': {
          const found = state.annotations.find((item) => item.id === event.annotationId);
          if (!found) return;
          const frameRect = frame.getBoundingClientRect();
          const pos = placeNearRect(event.rect, frameRect, 288, 220);
          setSelection(null);
          setFootnote(null);
          setDraftingNote(false);
          setActiveAnnotation({
            item: found,
            left: pos.left,
            top: pos.top,
            color: found.color,
            note: found.note,
          });
          break;
        }
        case 'bridge:dismiss': {
          setFootnote(null);
          setActiveAnnotation(null);
          break;
        }
        case 'bridge:image-click': {
          if (!isAllowedLightboxSrc(event.src, protocolOrigin, state.bookId)) break;
          setSelection(null);
          setActiveAnnotation(null);
          setFootnote(null);
          setLightbox({ src: event.src, alt: event.alt, scale: 1, tx: 0, ty: 0 });
          break;
        }
        case 'bridge:footnote-preview': {
          const frameRect = frame.getBoundingClientRect();
          const pos = placeNearRect(event.rect, frameRect, 320, 180);
          setSelection(null);
          setActiveAnnotation(null);
          setFootnote({
            label: event.label,
            text: event.text,
            href: event.href,
            left: pos.left,
            top: pos.top,
          });
          break;
        }
        case 'bridge:navigate-internal': {
          setFootnote(null);
          state.onNavigateInternal(event.href);
          break;
        }
        case 'bridge:navigate-external': {
          setFootnote(null);
          void navigator.clipboard?.writeText(event.url).catch(() => undefined);
          state.onExternal(event.url);
          break;
        }
        case 'bridge:chapter-edge': {
          setFootnote(null);
          state.onChapterEdge(event.direction);
          break;
        }
        case 'bridge:shortcut': {
          const action = shortcutFromKey(
            event.key,
            event.ctrl || event.meta,
            event.shift,
            Boolean(event.alt),
          );
          if (action) state.onShortcut(action);
          break;
        }
      }
    };

    return listenToBridge(frame, protocolOrigin, handle);
  }, [protocolOrigin, src]);

  // Push live settings updates without reloading the iframe.
  useEffect(() => {
    const frame = frameRef.current;
    if (!frame || !readyRef.current || !protocolOrigin) return;
    tellFrame.applySettings(frame, protocolOrigin, settings);
  }, [protocolOrigin, settings]);

  // Push live annotation updates without reloading the iframe.
  useEffect(() => {
    const frame = frameRef.current;
    if (!frame || !readyRef.current || !protocolOrigin) return;
    tellFrame.renderAnnotations(frame, protocolOrigin, annotations);
  }, [protocolOrigin, annotations]);

  // Execute same-chapter jumps (search hits, bookmarks, annotations, TOC fragments, footnotes).
  useEffect(() => {
    const frame = frameRef.current;
    if (!frame || !readyRef.current || !protocolOrigin || !tab.pending) return;
    tellFrame.jumpTo(frame, protocolOrigin, tab.pending);
    onRestored(tab.bookId);
  }, [protocolOrigin, tab.bookId, tab.pending, onRestored]);

  const clearFrameSelection = () => {
    const frame = frameRef.current;
    if (frame && protocolOrigin) tellFrame.clearSelection(frame, protocolOrigin);
  };

  const frameRect = frameRef.current?.getBoundingClientRect() ?? new DOMRect(0, 36, window.innerWidth, window.innerHeight - 62);
  const barWidth = draftingNote ? 288 : 240;
  const barHeight = draftingNote ? 168 : 38;
  const barPos = selection ? placeNearRect(selection.rect, frameRect, barWidth, barHeight) : null;

  return (
    <div
      className="reader"
      onMouseDown={() => {
        if (footnote) setFootnote(null);
      }}
    >
      {src ? (
        <iframe
          ref={frameRef}
          key={src}
          className="reader-frame"
          title={spineEntry?.title ?? `第 ${tab.spineIndex + 1} 章`}
          sandbox="allow-same-origin allow-scripts"
          src={src}
        />
      ) : (
        <div className="library-empty">
          <p className="library-empty-hint">本章内容不可用。</p>
        </div>
      )}

      {selection && barPos && (
        <div
          className={draftingNote ? 'annotation-popover' : 'floating-bar'}
          style={{ left: `${barPos.left}px`, top: `${barPos.top}px` }}
          onMouseDown={(event) => event.stopPropagation()}
        >
          <div className={draftingNote ? 'popover-row' : undefined} style={{ display: 'flex', alignItems: 'center', gap: '6px' }}>
            {COLORS.map((item) => (
              <button
                key={item.value}
                type="button"
                className={`swatch-btn${draftColor === item.value ? ' selected' : ''}`}
                title={`高亮：${item.label}`}
                onClick={() => {
                  setDraftColor(item.value);
                  if (!draftingNote) {
                    noteEdits.onAdd(selection, item.value, '');
                    setSelection(null);
                    clearFrameSelection();
                  }
                }}
              >
                <span className="swatch-dot" style={{ background: `var(--dot-${item.value})` }} />
              </button>
            ))}
            {!draftingNote && (
              <>
                <span className="bar-divider" />
                <button
                  type="button"
                  className="bar-action"
                  onClick={() => setDraftingNote(true)}
                >
                  批注
                </button>
                <button
                  type="button"
                  className="bar-action"
                  onClick={() => {
                    void navigator.clipboard
                      ?.writeText(selection.quoteExact)
                      .then(() => onNotice('已复制选中内容'))
                      .catch(() => onNotice('复制失败'));
                    setSelection(null);
                    clearFrameSelection();
                  }}
                >
                  复制
                </button>
              </>
            )}
          </div>

          {draftingNote && (
            <>
              <p className="popover-quote">{selection.quoteExact}</p>
              <textarea
                className="popover-textarea"
                placeholder="写下你的想法…"
                autoFocus
                value={draftText}
                onChange={(event) => setDraftText(event.target.value)}
                onKeyDown={(event) => {
                  if ((event.ctrlKey || event.metaKey) && event.key === 'Enter') {
                    noteEdits.onAdd(selection, draftColor, draftText.trim());
                    setSelection(null);
                    setDraftingNote(false);
                    setDraftText('');
                    clearFrameSelection();
                  } else if (event.key === 'Escape') {
                    setDraftingNote(false);
                  }
                }}
              />
              <div className="popover-row">
                <button
                  type="button"
                  className="inline-btn"
                  onClick={() => setDraftingNote(false)}
                >
                  取消
                </button>
                <button
                  type="button"
                  className="inline-btn primary"
                  onClick={() => {
                    noteEdits.onAdd(selection, draftColor, draftText.trim());
                    setSelection(null);
                    setDraftingNote(false);
                    setDraftText('');
                    clearFrameSelection();
                  }}
                >
                  保存批注
                </button>
              </div>
            </>
          )}
        </div>
      )}

      {activeAnnotation && (
        <div
          className="annotation-popover"
          style={{ left: `${activeAnnotation.left}px`, top: `${activeAnnotation.top}px` }}
          onMouseDown={(event) => event.stopPropagation()}
        >
          <p className="popover-quote">{activeAnnotation.item.quote_exact}</p>
          <div className="swatch-row">
            {COLORS.map((item) => (
              <button
                key={item.value}
                type="button"
                className={`swatch-btn${activeAnnotation.color === item.value ? ' selected' : ''}`}
                title={item.label}
                onClick={() => setActiveAnnotation((cur) => (cur ? { ...cur, color: item.value } : null))}
              >
                <span className="swatch-dot" style={{ background: `var(--dot-${item.value})` }} />
              </button>
            ))}
          </div>
          <textarea
            className="popover-textarea"
            placeholder="添加批注…"
            value={activeAnnotation.note}
            onChange={(event) =>
              setActiveAnnotation((cur) => (cur ? { ...cur, note: event.target.value } : null))
            }
          />
          <div className="popover-row">
            <button
              type="button"
              className="inline-btn danger"
              onClick={() => {
                noteEdits.onDelete(activeAnnotation.item.id);
                setActiveAnnotation(null);
              }}
            >
              删除
            </button>
            <div style={{ display: 'flex', gap: '6px' }}>
              <button type="button" className="inline-btn" onClick={() => setActiveAnnotation(null)}>
                取消
              </button>
              <button
                type="button"
                className="inline-btn primary"
                onClick={() => {
                  noteEdits.onUpdate(
                    activeAnnotation.item.id,
                    activeAnnotation.color,
                    activeAnnotation.note.trim(),
                  );
                  setActiveAnnotation(null);
                }}
              >
                保存
              </button>
            </div>
          </div>
        </div>
      )}
      {footnote && (
        <div
          className="footnote-popover"
          style={{ left: `${footnote.left}px`, top: `${footnote.top}px` }}
          onMouseDown={(event) => event.stopPropagation()}
          onKeyDown={(event) => {
            if (event.key === 'Escape') {
              event.stopPropagation();
              setFootnote(null);
            }
          }}
        >
          <div className="footnote-text">{footnote.text}</div>
          <div className="popover-row">
            <button type="button" className="inline-btn" onClick={() => setFootnote(null)}>
              关闭
            </button>
            <button
              type="button"
              className="inline-btn primary"
              onClick={() => {
                const targetHref = footnote.href;
                setFootnote(null);
                onNavigateInternal(targetHref);
              }}
            >
              跳转原文 →
            </button>
          </div>
        </div>
      )}

      {lightbox && (
        <div
          ref={lightboxRef}
          className="lightbox-overlay"
          tabIndex={-1}
          role="dialog"
          aria-modal="true"
          aria-label={lightbox.alt || '图片预览'}
          onMouseDown={(event) => event.stopPropagation()}
          onClick={(event) => {
            if (event.target === event.currentTarget) setLightbox(null);
          }}
          onKeyDown={(event) => {
            if (event.key === 'Escape') {
              event.preventDefault();
              event.stopPropagation();
              setLightbox(null);
            } else if (event.key === '+' || event.key === '=') {
              event.preventDefault();
              setLightbox((cur) =>
                cur ? { ...cur, scale: Math.min(4, Number((cur.scale + 0.25).toFixed(2))) } : null,
              );
            } else if (event.key === '-') {
              event.preventDefault();
              setLightbox((cur) => {
                if (!cur) return null;
                const next = Math.max(0.5, Number((cur.scale - 0.25).toFixed(2)));
                return { ...cur, scale: next, tx: next <= 1 ? 0 : cur.tx, ty: next <= 1 ? 0 : cur.ty };
              });
            }
          }}
          onWheel={(event) => {
            event.preventDefault();
            const delta = event.deltaY < 0 ? 0.2 : -0.2;
            setLightbox((cur) => {
              if (!cur) return null;
              const next = Math.max(0.5, Math.min(4, Number((cur.scale + delta).toFixed(2))));
              return {
                ...cur,
                scale: next,
                tx: next <= 1 ? 0 : cur.tx,
                ty: next <= 1 ? 0 : cur.ty,
              };
            });
          }}
          onMouseMove={(event) => {
            if (!dragRef.current) return;
            const dx = event.clientX - dragRef.current.startX;
            const dy = event.clientY - dragRef.current.startY;
            const origTx = dragRef.current.origTx;
            const origTy = dragRef.current.origTy;
            setLightbox((cur) => (cur ? { ...cur, tx: origTx + dx, ty: origTy + dy } : null));
          }}
          onMouseUp={() => {
            dragRef.current = null;
          }}
          onMouseLeave={() => {
            dragRef.current = null;
          }}
        >
          <div
            className="lightbox-toolbar"
            onClick={(event) => event.stopPropagation()}
            onMouseDown={(event) => event.stopPropagation()}
          >
            <button
              type="button"
              className="lightbox-btn"
              title="缩小 (-)"
              onClick={() =>
                setLightbox((cur) => {
                  if (!cur) return null;
                  const next = Math.max(0.5, Number((cur.scale - 0.25).toFixed(2)));
                  return { ...cur, scale: next, tx: next <= 1 ? 0 : cur.tx, ty: next <= 1 ? 0 : cur.ty };
                })
              }
            >
              −
            </button>
            <button
              type="button"
              className="lightbox-zoom-label"
              title="重置缩放"
              onClick={() => setLightbox((cur) => (cur ? { ...cur, scale: 1, tx: 0, ty: 0 } : null))}
            >
              {Math.round(lightbox.scale * 100)}%
            </button>
            <button
              type="button"
              className="lightbox-btn"
              title="放大 (+)"
              onClick={() =>
                setLightbox((cur) =>
                  cur ? { ...cur, scale: Math.min(4, Number((cur.scale + 0.25).toFixed(2))) } : null,
                )
              }
            >
              +
            </button>
            <button
              type="button"
              className="lightbox-btn"
              title="关闭 (Esc)"
              onClick={() => setLightbox(null)}
            >
              ×
            </button>
          </div>
          <img
            className={`lightbox-img${lightbox.scale > 1 ? ' draggable' : ''}`}
            src={lightbox.src}
            alt={lightbox.alt}
            draggable={false}
            style={{
              transform: `translate(${lightbox.tx}px, ${lightbox.ty}px) scale(${lightbox.scale})`,
            }}
            onMouseDown={(event) => {
              if (lightbox.scale <= 1 || event.button !== 0) return;
              event.preventDefault();
              event.stopPropagation();
              dragRef.current = {
                startX: event.clientX,
                startY: event.clientY,
                origTx: lightbox.tx,
                origTy: lightbox.ty,
              };
            }}
            onClick={(event) => event.stopPropagation()}
            onDoubleClick={(event) => {
              event.stopPropagation();
              setLightbox((cur) => {
                if (!cur) return null;
                const next = cur.scale > 1 ? 1 : 2;
                return { ...cur, scale: next, tx: 0, ty: 0 };
              });
            }}
          />
        </div>
      )}
    </div>
  );
}
