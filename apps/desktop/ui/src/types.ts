// The contracts of docs/03 as TypeScript: the JSON the Rust host sends and takes.

export type ThemeMode = 'dark' | 'sepia' | 'light';
export type FontPreset = 'serif' | 'sans' | 'mono';
export type LayoutMode = 'scrolled' | 'paginated';
export type HighlightColor = 'amber' | 'blue' | 'green' | 'rose' | 'slate';

export interface ReaderSettings {
  theme: ThemeMode;
  font_family: FontPreset;
  font_size_px: number;
  line_height: number;
  max_width_ch: number;
  layout_mode: LayoutMode;
}

export interface BookSummary {
  book_id: string;
  title: string;
  authors: string[];
  language: string | null;
  file_path: string;
  spine_count: number;
  overall_percent: number;
  last_opened_at: number;
  has_cover: boolean;
}

export interface TocEntry {
  id: string;
  label: string;
  href: string;
  fragment: string | null;
  spine_index: number | null;
  children: TocEntry[];
}

export interface SpineEntry {
  index: number;
  idref: string;
  href: string;
  linear: boolean;
  title: string | null;
}

export interface ReadingProgress {
  book_id: string;
  spine_index: number;
  char_offset: number;
  scroll_ratio: number;
  overall_percent: number;
  updated_at: number;
}

export interface BookDetail {
  summary: BookSummary;
  publisher: string | null;
  description: string | null;
  toc: TocEntry[];
  spine: SpineEntry[];
  progress: ReadingProgress;
}

export interface BookOpenPayload {
  detail: BookDetail;
  protocol_origin: string;
}

export interface Bookmark {
  id: string;
  book_id: string;
  spine_index: number;
  char_offset: number;
  excerpt: string;
  label: string | null;
  created_at: number;
}

export interface Annotation {
  id: string;
  book_id: string;
  spine_index: number;
  start_char: number;
  end_char: number;
  quote_exact: string;
  quote_prefix: string;
  quote_suffix: string;
  color: HighlightColor;
  note: string;
  created_at: number;
  updated_at: number;
}

export interface SearchHit {
  book_id: string;
  spine_index: number;
  chapter_title: string;
  char_offset: number;
  match_len: number;
  snippet: string;
  highlight_start: number;
  highlight_end: number;
}

export interface WorkspaceTab {
  book_id: string;
  spine_index: number;
  char_offset: number;
}

export interface WorkspaceTabsState {
  tabs: WorkspaceTab[];
  active_book_id: string | null;
}

export interface IndexStats {
  book_id: string;
  chapters_indexed: number;
  total_chars: number;
  indexed_at: number;
}

export interface UpdateProgressInput {
  book_id: string;
  spine_index: number;
  char_offset: number;
  scroll_ratio: number;
}

// What a failed command rejects with: `SerializableError`.
export interface InklineError {
  code: string;
  message: string;
}
