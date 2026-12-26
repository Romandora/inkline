import { useEffect, useRef, useState } from 'react';

import { chapterTitle, type NoteEdits } from '../App';
import { ipc } from '../ipc';
import type { Annotation, BookDetail, Bookmark, HighlightColor, SearchHit, TocEntry } from '../types';
import type { Jump } from './Reader';

export type Panel = 'toc' | 'notes' | 'search';

interface SidebarProps {
  panel: Panel;
  onPanel: (panel: Panel) => void;
  book: BookDetail;
  spineIndex: number;
  annotations: Annotation[];
  bookmarks: Bookmark[];
  noteEdits: NoteEdits;
  focusSignal: number;
  focusQuery: string;
  onSearched: (query: string) => void;
  onNavigate: (spineIndex: number, jump?: Jump) => void;
  onDeleteBookmark: (id: string) => void;
  onExport: () => void;
}

const COLOR_VAR: Record<HighlightColor, string> = {
  amber: 'var(--dot-amber)',
  blue: 'var(--dot-blue)',
  green: 'var(--dot-green)',
  rose: 'var(--dot-rose)',
  slate: 'var(--dot-slate)',
};

function TocItem({
  entry,
  depth,
  currentSpine,
  onSelect,
}: {
  entry: TocEntry;
  depth: number;
  currentSpine: number;
  onSelect: (spineIndex: number, fragment: string | null) => void;
}) {
  const [expanded, setExpanded] = useState(true);
  const hasChildren = entry.children.length > 0;
  const active = entry.spine_index === currentSpine;

  return (
    <div>
      <button
        type="button"
        className={`toc-row${active ? ' active' : ''}`}
        style={{ paddingLeft: `${10 + depth * 14}px` }}
        onClick={() => {
          if (entry.spine_index !== null) {
            onSelect(entry.spine_index, entry.fragment);
          } else if (hasChildren) {
            setExpanded((open) => !open);
          }
        }}
      >
        <span
          className="toc-caret"
          onClick={(event) => {
            if (hasChildren) {
              event.stopPropagation();
              setExpanded((open) => !open);
            }
          }}
        >
          {hasChildren ? (expanded ? '▾' : '▸') : ''}
        </span>
        <span className="toc-label">{entry.label}</span>
      </button>
      {hasChildren &&
        expanded &&
        entry.children.map((child) => (
          <TocItem
            key={child.id}
            entry={child}
            depth={depth + 1}
            currentSpine={currentSpine}
            onSelect={onSelect}
          />
        ))}
    </div>
  );
}

/// Slices a snippet by Unicode scalar offsets (aligning with inkline-core's `highlight_start`/`highlight_end`).
function SnippetText({ hit }: { hit: SearchHit }) {
  const chars = Array.from(hit.snippet);
  const start = Math.max(0, Math.min(chars.length, hit.highlight_start));
  const end = Math.max(start, Math.min(chars.length, hit.highlight_end));
  if (start === end) return <>{hit.snippet}</>;
  return (
    <>
      {chars.slice(0, start).join('')}
      <mark className="hit-mark">{chars.slice(start, end).join('')}</mark>
      {chars.slice(end).join('')}
    </>
  );
}

export function Sidebar({
  panel,
  onPanel,
  book,
  spineIndex,
  annotations,
  bookmarks,
  noteEdits,
  focusSignal,
  focusQuery,
  onSearched,
  onNavigate,
  onDeleteBookmark,
  onExport,
}: SidebarProps) {
  const [query, setQuery] = useState(focusQuery);
  const [hits, setHits] = useState<SearchHit[]>([]);
  const [searching, setSearching] = useState(false);
  const [indexedCount, setIndexedCount] = useState<number | null>(null);
  const inputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    if (panel === 'search') {
      inputRef.current?.focus();
      inputRef.current?.select();
    }
  }, [panel, focusSignal]);

  useEffect(() => {
    setHits([]);
    setIndexedCount(null);
  }, [book.summary.book_id]);

  useEffect(() => {
    const trimmed = query.trim();
    if (!trimmed) {
      setHits([]);
      setSearching(false);
      return;
    }
    let cancelled = false;
    setSearching(true);
    const timer = window.setTimeout(() => {
      void ipc
        .searchBook(book.summary.book_id, trimmed, 80)
        .then((found) => {
          if (!cancelled) {
            setHits(found);
            setSearching(false);
            onSearched(trimmed);
          }
        })
        .catch(() => {
          if (!cancelled) {
            setHits([]);
            setSearching(false);
          }
        });
    }, 180);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [book.summary.book_id, query, onSearched]);

  return (
    <aside className="sidebar" aria-label="阅读侧边栏">
      <div className="sidebar-tabs" role="tablist">
        <button
          type="button"
          role="tab"
          aria-selected={panel === 'toc'}
          className={`sidebar-tab${panel === 'toc' ? ' active' : ''}`}
          onClick={() => onPanel('toc')}
        >
          目录
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={panel === 'notes'}
          className={`sidebar-tab${panel === 'notes' ? ' active' : ''}`}
          onClick={() => onPanel('notes')}
        >
          批注 ({annotations.length + bookmarks.length})
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={panel === 'search'}
          className={`sidebar-tab${panel === 'search' ? ' active' : ''}`}
          onClick={() => onPanel('search')}
        >
          搜索
        </button>
      </div>

      <div className="sidebar-body">
        {panel === 'toc' &&
          (book.toc.length === 0 ? (
            <div className="sidebar-empty">本书未提供目录，可直接按章节顺序阅读。</div>
          ) : (
            book.toc.map((entry) => (
              <TocItem
                key={entry.id}
                entry={entry}
                depth={0}
                currentSpine={spineIndex}
                onSelect={(targetSpine, fragment) =>
                  onNavigate(targetSpine, fragment ? { fragment } : undefined)
                }
              />
            ))
          ))}

        {panel === 'notes' && (
          <div>
            <div className="notes-toolbar">
              <span className="library-count">
                {annotations.length} 批注 · {bookmarks.length} 书签
              </span>
              <button
                type="button"
                className="inline-btn"
                disabled={annotations.length === 0}
                onClick={onExport}
                title="导出全部批注为 Markdown 文件"
              >
                导出 Markdown
              </button>
            </div>

            {bookmarks.length > 0 && (
              <>
                <div className="notes-section-title">书签</div>
                {bookmarks.map((mark) => (
                  <div key={mark.id} className="note-card">
                    <div className="note-head">
                      <span className="note-badge">
                        {chapterTitle(book, mark.spine_index)}
                      </span>
                      <button
                        type="button"
                        className="inline-btn danger"
                        onClick={() => onDeleteBookmark(mark.id)}
                      >
                        删除
                      </button>
                    </div>
                    <p
                      className="note-quote"
                      onClick={() => onNavigate(mark.spine_index, { charOffset: mark.char_offset })}
                    >
                      {mark.label || mark.excerpt || `第 ${mark.spine_index + 1} 章`}
                    </p>
                  </div>
                ))}
              </>
            )}

            <div className="notes-section-title">高亮与批注</div>
            {annotations.length === 0 ? (
              <div className="sidebar-empty">划词即可添加高亮与批注。</div>
            ) : (
              annotations.map((item) => (
                <div key={item.id} className="note-card">
                  <div className="note-head">
                    <span className="note-badge">
                      <span
                        className="color-dot"
                        style={{ background: COLOR_VAR[item.color] }}
                      />
                      <span>{chapterTitle(book, item.spine_index)}</span>
                    </span>
                    <button
                      type="button"
                      className="inline-btn danger"
                      onClick={() => noteEdits.onDelete(item.id)}
                    >
                      删除
                    </button>
                  </div>
                  <p
                    className="note-quote"
                    style={{ borderLeftColor: COLOR_VAR[item.color] }}
                    onClick={() => onNavigate(item.spine_index, { charOffset: item.start_char })}
                  >
                    {item.quote_exact}
                  </p>
                  {item.note && <div className="note-body">{item.note}</div>}
                </div>
              ))
            )}
          </div>
        )}

        {panel === 'search' && (
          <div>
            <div className="search-box">
              <div className="search-input-row">
                <input
                  ref={inputRef}
                  type="search"
                  className="text-input"
                  placeholder="全书检索（支持中文短词）…"
                  value={query}
                  onChange={(event) => setQuery(event.target.value)}
                />
                <button
                  type="button"
                  className="inline-btn"
                  title="手动重建全文索引"
                  onClick={() => {
                    void ipc
                      .ensureIndexed(book.summary.book_id)
                      .then((stats) => {
                        setIndexedCount(stats.chapters_indexed);
                        onSearched(query.trim());
                      })
                      .catch(() => undefined);
                  }}
                >
                  索引
                </button>
              </div>
              <div className="search-meta">
                <span>
                  {searching
                    ? '检索中…'
                    : query.trim()
                      ? `${hits.length} 条命中`
                      : '输入关键词开始检索'}
                </span>
                {indexedCount !== null && <span>已索引 {indexedCount} 章</span>}
              </div>
            </div>

            {query.trim() && !searching && hits.length === 0 ? (
              <div className="sidebar-empty">没有找到「{query.trim()}」。</div>
            ) : (
              hits.map((hit, idx) => {
                const queryLen = Array.from(query.trim()).length;
                const highlightLength = Math.min(
                  256,
                  hit.highlight_end > hit.highlight_start
                    ? hit.highlight_end - hit.highlight_start
                    : queryLen,
                );
                return (
                <button
                  key={`${hit.spine_index}-${hit.char_offset}-${idx}`}
                  type="button"
                  className="hit-item"
                  onClick={() =>
                    onNavigate(hit.spine_index, {
                      charOffset: hit.char_offset,
                      ...(highlightLength > 0 ? { highlightLength } : {}),
                    })
                  }
                >
                  <span className="hit-chapter">
                    {hit.chapter_title || chapterTitle(book, hit.spine_index)}
                  </span>
                  <span className="hit-snippet">
                    <SnippetText hit={hit} />
                  </span>
                </button>
                );
              })
            )}
          </div>
        )}
      </div>
    </aside>
  );
}
