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

export type Jump = { charOffset: number } | { fragment: string } | { scrollRatio: number };

export type Selection = BridgeSelection;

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

  // Chapter src changes ONLY when switching chapter (never on live settings/annotations edits).
  const src = useMemo(() => {
    if (!spineEntry || !protocolOrigin) return null;
    return chapterUrl(protocolOrigin, tab.bookId, spineEntry.href, tab.spineIndex, settings.layout_mode);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [protocolOrigin, tab.bookId, tab.spineIndex, spineEntry?.href]);

  // Reset ready flag whenever a new chapter starts loading.
  useEffect(() => {
    readyRef.current = false;
    setSelection(null);
    setDraftingNote(false);
    setActiveAnnotation(null);
  }, [src]);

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
        case 'bridge:navigate-internal': {
          state.onNavigateInternal(event.href);
          break;
        }
        case 'bridge:navigate-external': {
          void navigator.clipboard?.writeText(event.url).catch(() => undefined);
          state.onExternal(event.url);
          break;
        }
        case 'bridge:chapter-edge': {
          state.onChapterEdge(event.direction);
          break;
        }
        case 'bridge:shortcut': {
          const action = shortcutFromKey(event.key, event.ctrl || event.meta, event.shift);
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
    <div className="reader">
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
    </div>
  );
}
