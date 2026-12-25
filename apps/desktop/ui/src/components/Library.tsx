import { useEffect, useState } from 'react';

import { ipc, messageOf } from '../ipc';
import type { BookSummary } from '../types';

interface LibraryProps {
  refresh: number;
  onOpen: (bookId: string) => void;
  onImport: () => void;
  onRemoved: (bookId: string) => void;
  onError: (message: string) => void;
}

function Cover({ book }: { book: BookSummary }) {
  const [url, setUrl] = useState<string | null>(null);

  useEffect(() => {
    if (!book.has_cover) {
      setUrl(null);
      return;
    }
    let cancelled = false;
    let created: string | null = null;
    void ipc
      .readCover(book.book_id)
      .then((cover) => {
        if (cancelled || !cover || cover.data.length === 0) return;
        created = URL.createObjectURL(
          new Blob([new Uint8Array(cover.data)], { type: cover.mime_type || 'application/octet-stream' }),
        );
        setUrl(created);
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
      if (created) URL.revokeObjectURL(created);
    };
  }, [book.book_id, book.has_cover]);

  if (url) {
    return (
      <div className="book-cover">
        <img src={url} alt={book.title} />
      </div>
    );
  }

  const authors = book.authors.length > 0 ? book.authors.join(' / ') : 'EPUB';
  return (
    <div className="book-cover">
      <span className="book-cover-placeholder-author">{authors}</span>
      <span className="book-cover-placeholder-title">{book.title}</span>
      <span className="book-cover-placeholder-mark" />
    </div>
  );
}

export function Library({ refresh, onOpen, onImport, onRemoved, onError }: LibraryProps) {
  const [books, setBooks] = useState<BookSummary[]>([]);
  const [query, setQuery] = useState('');
  const [loading, setLoading] = useState(true);
  const [confirmRemove, setConfirmRemove] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    const timer = window.setTimeout(() => {
      void ipc
        .listLibrary(query.trim() || null)
        .then((list) => {
          if (!cancelled) {
            setBooks(list);
            setLoading(false);
          }
        })
        .catch((error) => {
          if (!cancelled) {
            setLoading(false);
            onError(`加载书库失败：${messageOf(error)}`);
          }
        });
    }, query ? 150 : 0);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [refresh, query, onError]);

  const removeBook = async (book: BookSummary) => {
    try {
      await ipc.removeBook(book.book_id);
      setConfirmRemove(null);
      onRemoved(book.book_id);
    } catch (error) {
      onError(`移除失败：${messageOf(error)}`);
    }
  };

  return (
    <section className="library" aria-label="本地书库">
      <div className="library-header">
        <div className="library-title-group">
          <h1 className="library-title">书库</h1>
          <span className="library-count">{books.length} 本</span>
        </div>
        <div className="library-controls">
          <input
            type="search"
            className="text-input library-search"
            placeholder="筛选书名或作者…"
            value={query}
            onChange={(event) => setQuery(event.target.value)}
          />
          <button type="button" className="inline-btn primary" onClick={onImport}>
            导入 EPUB
          </button>
        </div>
      </div>

      {loading && books.length === 0 ? (
        <div className="library-empty">
          <p className="library-empty-hint">正在读取书库…</p>
        </div>
      ) : books.length === 0 ? (
        <div className="library-empty">
          <h2 className="library-empty-title">{query ? '没有匹配的书籍' : '书库还是空的'}</h2>
          <p className="library-empty-hint">
            {query ? '换个关键词试试。' : '点击右上角「导入 EPUB」，或直接将 .epub 文件拖入此窗口。'}
          </p>
          {!query && (
            <button type="button" className="inline-btn primary" onClick={onImport}>
              打开本地 EPUB (Ctrl+O)
            </button>
          )}
        </div>
      ) : (
        <div className="library-grid">
          {books.map((book) => {
            const percent = Math.max(0, Math.min(100, Math.round(book.overall_percent)));
            const author = book.authors.length > 0 ? book.authors.join(', ') : '未知作者';
            const confirming = confirmRemove === book.book_id;
            return (
              <article
                key={book.book_id}
                className="book-card"
                onClick={() => onOpen(book.book_id)}
                onContextMenu={(event) => {
                  event.preventDefault();
                  setConfirmRemove(book.book_id);
                }}
              >
                <Cover book={book} />
                <div className="book-meta">
                  <span className="book-title" title={book.title}>
                    {book.title}
                  </span>
                  <span className="book-author" title={author}>
                    {author}
                  </span>
                  <div className="book-progress-row">
                    <div className="progress-track">
                      <div className="progress-fill" style={{ width: `${percent}%` }} />
                    </div>
                    <span className="progress-label">{percent}%</span>
                  </div>
                </div>
                <div
                  className="book-card-footer"
                  onClick={(event) => event.stopPropagation()}
                >
                  <span>{book.spine_count} 章</span>
                  {confirming ? (
                    <span style={{ display: 'inline-flex', gap: '4px' }}>
                      <button
                        type="button"
                        className="inline-btn danger"
                        onClick={() => void removeBook(book)}
                      >
                        确认移除
                      </button>
                      <button
                        type="button"
                        className="inline-btn"
                        onClick={() => setConfirmRemove(null)}
                      >
                        取消
                      </button>
                    </span>
                  ) : (
                    <button
                      type="button"
                      className="inline-btn"
                      onClick={() => setConfirmRemove(book.book_id)}
                      title="仅从书库移除，绝不删除原 .epub 文件"
                    >
                      移除
                    </button>
                  )}
                </div>
              </article>
            );
          })}
        </div>
      )}
    </section>
  );
}
