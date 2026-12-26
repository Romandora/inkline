import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { open as openDialog, save as saveDialog } from '@tauri-apps/plugin-dialog';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { getCurrentWebview } from '@tauri-apps/api/webview';

import { Library } from './components/Library';
import { Reader, type Jump, type Selection } from './components/Reader';
import { SettingsPanel } from './components/SettingsPanel';
import { Sidebar, type Panel } from './components/Sidebar';
import { StatusBar } from './components/StatusBar';
import { TopBar } from './components/TopBar';
import { shortcutFromKey, type ShortcutAction } from './bridge';
import { ipc, messageOf } from './ipc';
import type {
  Annotation,
  BookDetail,
  Bookmark,
  BookOpenPayload,
  HighlightColor,
  ReaderSettings,
  TocEntry,
} from './types';

export interface HistoryPoint {
  spineIndex: number;
  charOffset: number;
  scrollRatio: number;
}

const HISTORY_LIMIT = 50;

// One open book. View state only: durable data lives in Rust/SQLite (ADR-06).
export interface Tab {
  bookId: string;
  book: BookDetail;
  spineIndex: number;
  charOffset: number;
  scrollRatio: number;
  page: number;
  pages: number;
  overallPercent: number;
  pending: Jump | null;
  restored: boolean;
  historyBack: HistoryPoint[];
  historyForward: HistoryPoint[];
}

export interface NoteEdits {
  onAdd: (selection: Selection, color: HighlightColor, note: string) => void;
  onUpdate: (id: string, color: HighlightColor | null, note: string | null) => void;
  onDelete: (id: string) => void;
}

const DEFAULT_SETTINGS: ReaderSettings = {
  theme: 'dark',
  font_family: 'serif',
  font_size_px: 18,
  line_height: 1.75,
  max_width_ch: 68,
  layout_mode: 'scrolled',
};

const PAGE_KEYS: Record<string, 'next' | 'prev'> = {
  ArrowRight: 'next',
  PageDown: 'next',
  ' ': 'next',
  ArrowLeft: 'prev',
  PageUp: 'prev',
};

function tocLabel(entries: TocEntry[], spineIndex: number): string | null {
  for (const entry of entries) {
    if (entry.spine_index === spineIndex) return entry.label;
    const nested = tocLabel(entry.children, spineIndex);
    if (nested !== null) return nested;
  }
  return null;
}

export function chapterTitle(book: BookDetail, spineIndex: number): string {
  const spine = book.spine[spineIndex];
  return spine?.title ?? tocLabel(book.toc, spineIndex) ?? `第 ${spineIndex + 1} 章`;
}

function isTyping(target: EventTarget | null): boolean {
  const element = target as HTMLElement | null;
  if (!element) return false;
  return element.tagName === 'INPUT' || element.tagName === 'TEXTAREA' || element.isContentEditable;
}

export default function App() {
  const [settings, setSettings] = useState<ReaderSettings>(DEFAULT_SETTINGS);
  const [tabs, setTabs] = useState<Tab[]>([]);
  const [activeId, setActiveId] = useState<string | null>(null);
  const [view, setView] = useState<'library' | 'reader'>('library');
  const [protocolOrigin, setProtocolOrigin] = useState('');
  const [sidebar, setSidebar] = useState<{ open: boolean; panel: Panel }>({ open: true, panel: 'toc' });
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [immersive, setImmersive] = useState(false);
  const [atTopEdge, setAtTopEdge] = useState(false);
  const [dragging, setDragging] = useState(false);
  const [booted, setBooted] = useState(false);
  const [annotations, setAnnotations] = useState<Annotation[]>([]);
  const [bookmarks, setBookmarks] = useState<Bookmark[]>([]);
  const [notice, setNotice] = useState<string | null>(null);
  const [libraryRefresh, setLibraryRefresh] = useState(0);
  const [searchFocus, setSearchFocus] = useState(0);
  const [focusQuery, setFocusQuery] = useState('');

  const reader = useRef<{ turn: (direction: 'next' | 'prev') => void } | null>(null);
  const tabsRef = useRef<Tab[]>(tabs);
  tabsRef.current = tabs;
  const saveTimers = useRef<Map<string, number>>(new Map());

  const active = useMemo(() => tabs.find((tab) => tab.bookId === activeId) ?? null, [tabs, activeId]);

  // ── Opening and closing ─────────────────────────────────────────────────────────────

  const openPayload = useCallback(
    async (payload: BookOpenPayload, where?: { spineIndex?: number; jump?: Jump }) => {
      const { detail } = payload;
      const last = Math.max(0, detail.spine.length - 1);
      const spineIndex = Math.min(where?.spineIndex ?? detail.progress.spine_index, last);
      const fresh: Tab = {
        bookId: detail.summary.book_id,
        book: detail,
        spineIndex,
        charOffset: detail.progress.char_offset,
        scrollRatio: detail.progress.scroll_ratio,
        page: 0,
        pages: 1,
        overallPercent: detail.progress.overall_percent,
        pending: where?.jump ?? null,
        restored: false,
        historyBack: [],
        historyForward: [],
      };
      setProtocolOrigin(payload.protocol_origin);
      setTabs((open) => {
        const at = open.findIndex((tab) => tab.bookId === fresh.bookId);
        const tab = at < 0 || where ? fresh : { ...open[at], book: detail };
        const next = open.slice();
        if (at < 0) next.push(tab);
        else next[at] = tab;
        return next;
      });
      setActiveId(fresh.bookId);
      setView('reader');
      void ipc.ensureIndexed(fresh.bookId).catch(() => undefined);
    },
    [],
  );

  const openPath = useCallback(
    async (path: string) => {
      try {
        await openPayload(await ipc.openBook(path));
        setLibraryRefresh((count) => count + 1);
      } catch (error) {
        setNotice(`无法打开：${messageOf(error)}`);
      }
    },
    [openPayload],
  );

  const openById = useCallback(
    async (bookId: string) => {
      try {
        await openPayload(await ipc.openBookById(bookId));
      } catch (error) {
        setNotice(`无法打开：${messageOf(error)}`);
        setLibraryRefresh((count) => count + 1);
      }
    },
    [openPayload],
  );

  const pickFile = useCallback(async () => {
    try {
      const picked = await openDialog({
        multiple: false,
        directory: false,
        filters: [{ name: 'EPUB', extensions: ['epub'] }],
      });
      if (typeof picked === 'string') void openPath(picked);
    } catch (error) {
      setNotice(`无法打开文件选择器：${messageOf(error)}`);
    }
  }, [openPath]);

  const closeTab = useCallback(
    (bookId: string) => {
      const timer = saveTimers.current.get(bookId);
      if (timer !== undefined) {
        window.clearTimeout(timer);
        saveTimers.current.delete(bookId);
      }
      setTabs((open) => {
        const at = open.findIndex((tab) => tab.bookId === bookId);
        const next = open.filter((tab) => tab.bookId !== bookId);
        if (activeId === bookId) {
          setActiveId(next[Math.min(at, next.length - 1)]?.bookId ?? null);
          if (next.length === 0) setView('library');
        }
        return next;
      });
    },
    [activeId],
  );

  // ── Moving around & navigation history (V2-03) ─────────────────────────────────────

  const goTo = useCallback(
    (
      bookId: string,
      spineIndex: number,
      jump: Jump | null = null,
      options?: { recordHistory?: boolean },
    ) => {
      const recordHistory = options?.recordHistory ?? true;
      setActiveId(bookId);
      setView('reader');
      setTabs((open) =>
        open.map((tab) => {
          if (tab.bookId !== bookId || spineIndex < 0 || spineIndex >= tab.book.spine.length) {
            return tab;
          }
          const sameChapter = tab.spineIndex === spineIndex;
          const nextJump: Jump | null = jump ?? (sameChapter ? { charOffset: 0 } : null);

          let historyBack = tab.historyBack;
          let historyForward = tab.historyForward;
          if (recordHistory) {
            const current: HistoryPoint = {
              spineIndex: tab.spineIndex,
              charOffset: tab.charOffset,
              scrollRatio: tab.scrollRatio,
            };
            let shouldPush = !sameChapter;
            if (sameChapter) {
              if (nextJump && 'charOffset' in nextJump) {
                shouldPush = Math.abs(nextJump.charOffset - current.charOffset) >= 20;
              } else if (nextJump && 'fragment' in nextJump) {
                shouldPush = true;
              } else if (nextJump && 'scrollRatio' in nextJump) {
                shouldPush = Math.abs(nextJump.scrollRatio - current.scrollRatio) >= 0.02;
              } else if (!nextJump) {
                shouldPush = current.charOffset >= 20;
              }
            }
            if (shouldPush) {
              const appended = [...historyBack, current];
              historyBack =
                appended.length > HISTORY_LIMIT
                  ? appended.slice(appended.length - HISTORY_LIMIT)
                  : appended;
              historyForward = [];
            }
          }

          if (sameChapter) {
            return {
              ...tab,
              pending: nextJump,
              charOffset: nextJump && 'charOffset' in nextJump ? nextJump.charOffset : tab.charOffset,
              historyBack,
              historyForward,
            };
          }
          return {
            ...tab,
            spineIndex,
            page: 0,
            pages: 1,
            scrollRatio: 0,
            pending: nextJump,
            restored: false,
            charOffset: nextJump && 'charOffset' in nextJump ? nextJump.charOffset : 0,
            historyBack,
            historyForward,
          };
        }),
      );
    },
    [],
  );

  const goBack = useCallback(() => {
    const currentTab = tabsRef.current.find((tab) => tab.bookId === activeId);
    if (!currentTab || currentTab.historyBack.length === 0) return;
    const target = currentTab.historyBack[currentTab.historyBack.length - 1];
    const point: HistoryPoint = {
      spineIndex: currentTab.spineIndex,
      charOffset: currentTab.charOffset,
      scrollRatio: currentTab.scrollRatio,
    };
    setTabs((open) =>
      open.map((tab) => {
        if (tab.bookId !== currentTab.bookId || tab.historyBack.length === 0) return tab;
        const nextForward = [...tab.historyForward, point];
        return {
          ...tab,
          historyBack: tab.historyBack.slice(0, -1),
          historyForward:
            nextForward.length > HISTORY_LIMIT
              ? nextForward.slice(nextForward.length - HISTORY_LIMIT)
              : nextForward,
        };
      }),
    );
    const jump: Jump =
      target.charOffset > 0
        ? { charOffset: target.charOffset }
        : target.scrollRatio > 0
          ? { scrollRatio: target.scrollRatio }
          : { charOffset: 0 };
    goTo(currentTab.bookId, target.spineIndex, jump, { recordHistory: false });
  }, [activeId, goTo]);

  const goForward = useCallback(() => {
    const currentTab = tabsRef.current.find((tab) => tab.bookId === activeId);
    if (!currentTab || currentTab.historyForward.length === 0) return;
    const target = currentTab.historyForward[currentTab.historyForward.length - 1];
    const point: HistoryPoint = {
      spineIndex: currentTab.spineIndex,
      charOffset: currentTab.charOffset,
      scrollRatio: currentTab.scrollRatio,
    };
    setTabs((open) =>
      open.map((tab) => {
        if (tab.bookId !== currentTab.bookId || tab.historyForward.length === 0) return tab;
        const nextBack = [...tab.historyBack, point];
        return {
          ...tab,
          historyBack:
            nextBack.length > HISTORY_LIMIT
              ? nextBack.slice(nextBack.length - HISTORY_LIMIT)
              : nextBack,
          historyForward: tab.historyForward.slice(0, -1),
        };
      }),
    );
    const jump: Jump =
      target.charOffset > 0
        ? { charOffset: target.charOffset }
        : target.scrollRatio > 0
          ? { scrollRatio: target.scrollRatio }
          : { charOffset: 0 };
    goTo(currentTab.bookId, target.spineIndex, jump, { recordHistory: false });
  }, [activeId, goTo]);

  const stepChapter = useCallback(
    (direction: 'next' | 'prev') => {
      if (!active) return;
      const target = active.spineIndex + (direction === 'next' ? 1 : -1);
      if (target < 0 || target >= active.book.spine.length) return;
      goTo(active.bookId, target);
    },
    [active, goTo],
  );

  const onRestored = useCallback((bookId: string) => {
    setTabs((open) =>
      open.map((tab) => (tab.bookId === bookId ? { ...tab, restored: true, pending: null } : tab)),
    );
  }, []);

  // Per-book debounced progress persistence.
  const onProgress = useCallback(
    (
      bookId: string,
      spineIndex: number,
      progress: { charOffset: number; scrollRatio: number; currentPage: number; totalPages: number },
    ) => {
      setTabs((open) =>
        open.map((tab) =>
          tab.bookId === bookId && tab.spineIndex === spineIndex
            ? {
                ...tab,
                charOffset: progress.charOffset,
                scrollRatio: progress.scrollRatio,
                page: progress.currentPage,
                pages: progress.totalPages,
              }
            : tab,
        ),
      );
      const pending = saveTimers.current.get(bookId);
      if (pending !== undefined) window.clearTimeout(pending);
      const timer = window.setTimeout(() => {
        saveTimers.current.delete(bookId);
        void ipc
          .saveProgress({
            book_id: bookId,
            spine_index: spineIndex,
            char_offset: progress.charOffset,
            scroll_ratio: progress.scrollRatio,
          })
          .then((saved) =>
            setTabs((open) =>
              open.map((tab) =>
                tab.bookId === bookId
                  ? { ...tab, overallPercent: saved.overall_percent }
                  : tab,
              ),
            ),
          )
          .catch(() => undefined);
      }, 600);
      saveTimers.current.set(bookId, timer);
    },
    [],
  );

  // ── Notes ───────────────────────────────────────────────────────────────────────────

  const reloadNotes = useCallback(async (bookId: string) => {
    try {
      const [notes, marks] = await Promise.all([ipc.listAnnotations(bookId), ipc.listBookmarks(bookId)]);
      setAnnotations(notes);
      setBookmarks(marks);
    } catch (error) {
      setNotice(`无法读取笔记：${messageOf(error)}`);
    }
  }, []);

  const noteEdits = useMemo<NoteEdits>(
    () => ({
      onAdd: async (selection, color, note) => {
        const current = tabsRef.current.find((tab) => tab.bookId === activeId);
        if (!current) return;
        try {
          const added = await ipc.addAnnotation({
            book_id: current.bookId,
            spine_index: current.spineIndex,
            start_char: selection.startChar,
            end_char: selection.endChar,
            quote_exact: selection.quoteExact,
            quote_prefix: selection.quotePrefix,
            quote_suffix: selection.quoteSuffix,
            color,
            note,
          });
          setAnnotations((open) => [...open, added]);
        } catch (error) {
          setNotice(`无法保存批注：${messageOf(error)}`);
        }
      },
      onUpdate: async (id, color, note) => {
        try {
          const updated = await ipc.updateAnnotation({ id, color, note });
          setAnnotations((open) => open.map((item) => (item.id === id ? updated : item)));
        } catch (error) {
          setNotice(`无法保存批注：${messageOf(error)}`);
        }
      },
      onDelete: async (id) => {
        try {
          await ipc.deleteAnnotation(id);
          setAnnotations((open) => open.filter((item) => item.id !== id));
        } catch (error) {
          setNotice(`无法删除批注：${messageOf(error)}`);
        }
      },
    }),
    [activeId],
  );

  const toggleBookmark = useCallback(async () => {
    const current = tabsRef.current.find((tab) => tab.bookId === activeId);
    if (!current) return;
    try {
      const here = bookmarks.find(
        (mark) => mark.spine_index === current.spineIndex && mark.char_offset === current.charOffset,
      );
      if (here) {
        await ipc.deleteBookmark(here.id);
        setBookmarks((open) => open.filter((mark) => mark.id !== here.id));
      } else {
        const added = await ipc.addBookmark({
          book_id: current.bookId,
          spine_index: current.spineIndex,
          char_offset: current.charOffset,
          label: null,
        });
        setBookmarks((open) => [...open, added]);
      }
    } catch (error) {
      setNotice(`无法保存书签：${messageOf(error)}`);
    }
  }, [activeId, bookmarks]);

  // ── Settings ────────────────────────────────────────────────────────────────────────

  const updateSettings = useCallback((patch: Partial<ReaderSettings>) => {
    setSettings((current) => ({ ...current, ...patch }));
  }, []);

  // ── Startup & window listeners ──────────────────────────────────────────────────────

  const openPathRef = useRef(openPath);
  openPathRef.current = openPath;

  const openMany = useCallback(async (paths: string[]) => {
    const books = paths.filter((path) => path.toLowerCase().endsWith('.epub'));
    for (const path of books) {
      await openPathRef.current(path);
    }
  }, []);

  useEffect(() => {
    let alive = true;
    let unlistenOpen: UnlistenFn | null = null;
    (async () => {
      // Listen for single-instance file forwards before draining cold-start launch files.
      try {
        unlistenOpen = await listen<string[]>('inkline://open-files', (event) => {
          if (!alive || !Array.isArray(event.payload)) return;
          void openMany(event.payload);
        });
      } catch {
        // Non-Tauri / test runtime.
      }

      const [savedSettings, workspace, origin] = await Promise.all([
        ipc.getSettings().catch(() => DEFAULT_SETTINGS),
        ipc.getWorkspaceTabs().catch(() => null),
        ipc.protocolOrigin().catch(() => ''),
      ]);
      if (alive) {
        setSettings(savedSettings);
        if (origin) setProtocolOrigin(origin);
      }
      const restoredTabs: Tab[] = [];
      for (const saved of workspace?.tabs ?? []) {
        try {
          const payload = await ipc.openBookById(saved.book_id);
          const { detail } = payload;
          if (alive) setProtocolOrigin(payload.protocol_origin);
          const last = Math.max(0, detail.spine.length - 1);
          restoredTabs.push({
            bookId: detail.summary.book_id,
            book: detail,
            spineIndex: Math.min(saved.spine_index, last),
            charOffset: saved.char_offset,
            scrollRatio: detail.progress.scroll_ratio,
            page: 0,
            pages: 1,
            overallPercent: detail.progress.overall_percent,
            pending: saved.char_offset > 0 ? { charOffset: saved.char_offset } : null,
            restored: false,
            historyBack: [],
            historyForward: [],
          });
        } catch {
          // File removed or moved away: drop silently.
        }
      }
      if (!alive) return;
      setTabs(restoredTabs);
      const front = workspace?.active_book_id;
      setActiveId(
        restoredTabs.some((tab) => tab.bookId === front) ? (front ?? null) : (restoredTabs[0]?.bookId ?? null),
      );
      setView(restoredTabs.length > 0 ? 'reader' : 'library');

      const launchFiles = await ipc.takeLaunchFiles().catch(() => [] as string[]);
      if (!alive) return;
      setBooted(true);
      if (launchFiles.length > 0) {
        await openMany(launchFiles);
      }
    })();
    return () => {
      alive = false;
      unlistenOpen?.();
    };
  }, [openMany]);

  useEffect(() => {
    document.documentElement.dataset.theme = settings.theme;
  }, [settings.theme]);

  useEffect(() => {
    if (!booted) return;
    const timer = window.setTimeout(() => void ipc.saveSettings(settings).catch(() => undefined), 300);
    return () => window.clearTimeout(timer);
  }, [settings, booted]);

  useEffect(() => {
    if (!booted) return;
    const timer = window.setTimeout(() => {
      void ipc
        .saveWorkspaceTabs({
          tabs: tabs.map((tab) => ({
            book_id: tab.bookId,
            spine_index: tab.spineIndex,
            char_offset: tab.charOffset,
          })),
          active_book_id: activeId,
        })
        .catch(() => undefined);
    }, 500);
    return () => window.clearTimeout(timer);
  }, [tabs, activeId, booted]);

  useEffect(() => {
    if (active) {
      void reloadNotes(active.bookId);
    } else {
      setAnnotations([]);
      setBookmarks([]);
    }
  }, [active?.bookId, reloadNotes]);

  useEffect(() => {
    if (notice === null) return;
    const timer = window.setTimeout(() => setNotice(null), 5000);
    return () => window.clearTimeout(timer);
  }, [notice]);

  useEffect(() => {
    const win = getCurrentWindow();
    let unlisten: (() => void) | null = null;
    let alive = true;
    void win
      .onResized(() => {
        void win.isFullscreen().then((full) => alive && setImmersive(full));
      })
      .then((stop) => {
        if (alive) unlisten = stop;
        else stop();
      })
      .catch(() => undefined);
    void win.isFullscreen().then((full) => alive && setImmersive(full)).catch(() => undefined);
    return () => {
      alive = false;
      unlisten?.();
    };
  }, []);

  useEffect(() => {
    let unlisten: (() => void) | null = null;
    let alive = true;
    void getCurrentWebview()
      .onDragDropEvent((event) => {
        const payload = event.payload;
        if (payload.type === 'enter' || payload.type === 'over') {
          setDragging(true);
        } else {
          setDragging(false);
          if (payload.type === 'drop') {
            for (const path of payload.paths) {
              if (path.toLowerCase().endsWith('.epub')) void openPath(path);
            }
          }
        }
      })
      .then((stop) => {
        if (alive) unlisten = stop;
        else stop();
      })
      .catch(() => undefined);
    return () => {
      alive = false;
      unlisten?.();
    };
  }, [openPath]);

  useEffect(() => {
    const moved = (event: MouseEvent) => setAtTopEdge(immersive && event.clientY <= 4);
    window.addEventListener('mousemove', moved);
    return () => window.removeEventListener('mousemove', moved);
  }, [immersive]);

  const toggleImmersive = useCallback(async () => {
    try {
      const win = getCurrentWindow();
      await win.setFullscreen(!(await win.isFullscreen()));
    } catch (error) {
      setNotice(`无法切换全屏：${messageOf(error)}`);
    }
  }, []);

  // ── Keyboard shortcuts (docs/03 §4.3, shared by shell window and chapter iframe) ───

  const runShortcut = useCallback(
    (action: ShortcutAction) => {
      switch (action) {
        case 'open':
          void pickFile();
          break;
        case 'close-tab':
          if (activeId) closeTab(activeId);
          break;
        case 'next-tab':
        case 'prev-tab': {
          if (tabs.length === 0) return;
          const at = tabs.findIndex((tab) => tab.bookId === activeId);
          const step = action === 'prev-tab' ? -1 : 1;
          const next = at < 0 ? 0 : (at + step + tabs.length) % tabs.length;
          setActiveId(tabs[next].bookId);
          setView('reader');
          break;
        }
        case 'search':
          if (activeId) {
            setSidebar({ open: true, panel: 'search' });
            setSearchFocus((count) => count + 1);
          }
          break;
        case 'toggle-sidebar':
          setSidebar((now) => ({ ...now, open: !now.open }));
          break;
        case 'bookmark':
          void toggleBookmark();
          break;
        case 'font-inc':
          setSettings((now) => ({ ...now, font_size_px: Math.min(96, now.font_size_px + 1) }));
          break;
        case 'font-dec':
          setSettings((now) => ({ ...now, font_size_px: Math.max(8, now.font_size_px - 1) }));
          break;
        case 'fullscreen':
          void toggleImmersive();
          break;
        case 'nav-back':
          goBack();
          break;
        case 'nav-forward':
          goForward();
          break;
      }
    },
    [activeId, tabs, pickFile, closeTab, toggleBookmark, toggleImmersive, goBack, goForward],
  );

  useEffect(() => {
    const down = (event: KeyboardEvent) => {
      const control = event.ctrlKey || event.metaKey;
      const action = shortcutFromKey(event.key, control, event.shiftKey, event.altKey);
      if (action) {
        event.preventDefault();
        runShortcut(action);
        return;
      }
      if (
        !isTyping(event.target) &&
        !control &&
        !event.altKey &&
        event.key in PAGE_KEYS &&
        view === 'reader'
      ) {
        event.preventDefault();
        reader.current?.turn(PAGE_KEYS[event.key]);
      }
    };
    window.addEventListener('keydown', down);
    return () => window.removeEventListener('keydown', down);
  }, [view, runShortcut]);

  // ── Render ──────────────────────────────────────────────────────────────────────────

  const showingReader = view === 'reader' && active !== null;
  const chapterAnnotations = useMemo(
    () => (active ? annotations.filter((note) => note.spine_index === active.spineIndex) : []),
    [annotations, active],
  );

  return (
    <div
      className={`app${immersive ? ' immersive' : ''}${immersive && atTopEdge ? ' top-hover' : ''}`}
      onMouseDown={() => setSettingsOpen(false)}
    >
      <TopBar
        tabs={tabs}
        activeId={activeId}
        showingLibrary={!showingReader}
        sidebarOpen={sidebar.open}
        onLibrary={() => setView('library')}
        onActivate={(id) => {
          setActiveId(id);
          setView('reader');
        }}
        onClose={closeTab}
        onAdd={() => void pickFile()}
        onSettings={() => setSettingsOpen((open) => !open)}
        onSearch={() => {
          if (active) {
            setSidebar({ open: true, panel: 'search' });
            setSearchFocus((count) => count + 1);
          }
        }}
        onToggleSidebar={() => setSidebar((now) => ({ ...now, open: !now.open }))}
      />

      <main className="main">
        {sidebar.open && active && showingReader && (
          <Sidebar
            panel={sidebar.panel}
            onPanel={(panel) => setSidebar({ open: true, panel })}
            book={active.book}
            spineIndex={active.spineIndex}
            annotations={annotations}
            bookmarks={bookmarks}
            noteEdits={noteEdits}
            focusSignal={searchFocus}
            focusQuery={focusQuery}
            onSearched={setFocusQuery}
            onNavigate={(spineIndex, jump) => goTo(active.bookId, spineIndex, jump ?? null)}
            onDeleteBookmark={async (id) => {
              try {
                await ipc.deleteBookmark(id);
                setBookmarks((open) => open.filter((mark) => mark.id !== id));
              } catch (error) {
                setNotice(`无法删除书签：${messageOf(error)}`);
              }
            }}
            onExport={async () => {
              try {
                const target = await saveDialog({
                  defaultPath: safeMarkdownFilename(active.book.summary.title),
                  filters: [{ name: 'Markdown', extensions: ['md'] }],
                });
                if (target) {
                  await ipc.exportNotesTo(active.bookId, target);
                  setNotice(`已导出到 ${target}`);
                }
              } catch (error) {
                setNotice(`无法导出：${messageOf(error)}`);
              }
            }}
          />
        )}

        <section className="content">
          {showingReader && active ? (
            <Reader
              key={active.bookId}
              tab={active}
              spineEntry={active.book.spine[active.spineIndex]}
              settings={settings}
              protocolOrigin={protocolOrigin}
              annotations={chapterAnnotations}
              noteEdits={noteEdits}
              onProgress={onProgress}
              onRestored={onRestored}
              onChapterEdge={stepChapter}
              onShortcut={runShortcut}
              onNavigateInternal={(href) => {
                const target = internalTarget(active.book, protocolOrigin, href);
                if (target) {
                  goTo(active.bookId, target.spineIndex, target.fragment ? { fragment: target.fragment } : null);
                }
              }}
              onExternal={(url) => setNotice(`外部链接已阻止直接跳转（已复制到剪贴板）：${url}`)}
              onNotice={setNotice}
              turnRef={reader}
            />
          ) : (
            <Library
              protocolOrigin={protocolOrigin}
              onOpen={(id) => void openById(id)}
              onImport={() => void pickFile()}
              onRemoved={(removedId) => {
                closeTab(removedId);
                setLibraryRefresh((count) => count + 1);
              }}
              refresh={libraryRefresh}
              onError={setNotice}
            />
          )}
          {dragging && <div className="drop-veil">松开以打开 EPUB</div>}
        </section>
      </main>

      <StatusBar
        showingReader={showingReader}
        tab={active}
        immersive={immersive}
        onLibrary={() => setView('library')}
        onPrevChapter={() => stepChapter('prev')}
        onNextChapter={() => stepChapter('next')}
        onNavBack={goBack}
        onNavForward={goForward}
      />

      {settingsOpen && (
        <div onMouseDown={(event) => event.stopPropagation()}>
          <SettingsPanel
            settings={settings}
            onChange={updateSettings}
            onClose={() => setSettingsOpen(false)}
          />
        </div>
      )}

      {notice !== null && (
        <div className="notice" role="status" onClick={() => setNotice(null)}>
          {notice}
        </div>
      )}
    </div>
  );
}

function internalTarget(
  book: BookDetail,
  origin: string,
  href: string,
): { spineIndex: number; fragment: string } | null {
  let url: URL;
  try {
    url = new URL(href);
  } catch {
    return null;
  }
  if (url.origin !== origin) return null;
  const prefix = `/book/${book.summary.book_id}/raw/`;
  let path = '';
  try {
    path = decodeURIComponent(url.pathname);
  } catch {
    return null;
  }
  if (!path.toLowerCase().startsWith(prefix.toLowerCase())) return null;
  const inside = path.slice(prefix.length);
  const spineIndex = book.spine.findIndex((item) => item.href.toLowerCase() === inside.toLowerCase());
  if (spineIndex < 0) return null;
  return { spineIndex, fragment: url.hash.replace(/^#/, '') };
}

function safeMarkdownFilename(title: string): string {
  const cleaned = title
    .replace(/[\\/:*?"<>|]/g, '-')
    .replace(/^[\s.]+|[\s.]+$/g, '');
  return `${cleaned || 'notes'}.md`;
}
