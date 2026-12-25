// The IPC commands of docs/03 §4.1, called as the UI calls them: camelCase keys, the
// snake_case fields of the value objects inside.

import { invoke } from '@tauri-apps/api/core';

import type {
  Annotation,
  BookOpenPayload,
  BookSummary,
  Bookmark,
  HighlightColor,
  IndexStats,
  ReaderSettings,
  ReadingProgress,
  SearchHit,
  UpdateProgressInput,
  WorkspaceTabsState,
} from './types';

function call<T>(command: string, args: Record<string, unknown> = {}): Promise<T> {
  return invoke<T>(command, args);
}

// The message of whatever a command rejected with.
export function messageOf(error: unknown): string {
  if (error && typeof error === 'object' && 'message' in error) {
    return String((error as { message: unknown }).message);
  }
  return String(error);
}

export const ipc = {
  openBook: (path: string) => call<BookOpenPayload>('cmd_open_book', { path }),
  openBookById: (bookId: string) => call<BookOpenPayload>('cmd_open_book_by_id', { bookId }),
  listLibrary: (query: string | null) => call<BookSummary[]>('cmd_list_library', { query }),
  removeBook: (bookId: string) => call<void>('cmd_remove_book', { bookId }),
  ensureIndexed: (bookId: string) => call<IndexStats>('cmd_ensure_indexed', { bookId }),
  searchBook: (bookId: string, query: string, limit: number | null = null) =>
    call<SearchHit[]>('cmd_search_book', { bookId, query, limit }),
  saveProgress: (input: UpdateProgressInput) => call<ReadingProgress>('cmd_save_progress', { input }),
  listBookmarks: (bookId: string) => call<Bookmark[]>('cmd_list_bookmarks', { bookId }),
  addBookmark: (input: { book_id: string; spine_index: number; char_offset: number; label: string | null }) =>
    call<Bookmark>('cmd_add_bookmark', { input }),
  deleteBookmark: (bookmarkId: string) => call<void>('cmd_delete_bookmark', { bookmarkId }),
  listAnnotations: (bookId: string, spineIndex: number | null = null) =>
    call<Annotation[]>('cmd_list_annotations', { bookId, spineIndex }),
  addAnnotation: (input: {
    book_id: string;
    spine_index: number;
    start_char: number;
    end_char: number;
    quote_exact: string;
    quote_prefix: string;
    quote_suffix: string;
    color: HighlightColor;
    note: string;
  }) => call<Annotation>('cmd_add_annotation', { input }),
  updateAnnotation: (input: { id: string; color: HighlightColor | null; note: string | null }) =>
    call<Annotation>('cmd_update_annotation', { input }),
  deleteAnnotation: (annotationId: string) => call<void>('cmd_delete_annotation', { annotationId }),
  exportAnnotationsMarkdown: (bookId: string) => call<string>('cmd_export_annotations_markdown', { bookId }),
  getSettings: () => call<ReaderSettings>('cmd_get_settings'),
  saveSettings: (settings: ReaderSettings) => call<void>('cmd_save_settings', { settings }),
  getWorkspaceTabs: () => call<WorkspaceTabsState>('cmd_get_workspace_tabs'),
  saveWorkspaceTabs: (state: WorkspaceTabsState) => call<void>('cmd_save_workspace_tabs', { state }),
  // The cover as its bytes; `null` when the book has none.
  readCover: (bookId: string) =>
    call<{ mime_type: string; data: number[] } | null>('cmd_read_book_cover', { bookId }),
  exportNotesTo: (bookId: string, path: string) =>
    call<string>('cmd_export_annotations_markdown_to', { bookId, path }),
  takeLaunchFiles: () => call<string[]>('cmd_take_launch_files'),
};
