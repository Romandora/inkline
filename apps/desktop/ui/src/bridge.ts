// The host's side of the reader bridge (docs/03 §4.2): what a chapter frame says, how it is
// checked, and how it is told what to do.

import type { Annotation, LayoutMode, ReaderSettings } from './types';

export const BRIDGE_CHANNEL = 'inkline-bridge-v1';

export interface Rect {
  left: number;
  top: number;
  right: number;
  bottom: number;
  width: number;
  height: number;
}

export interface BridgeSelection {
  startChar: number;
  endChar: number;
  quoteExact: string;
  quotePrefix: string;
  quoteSuffix: string;
  rect: Rect | null;
}

export interface BridgeProgress {
  charOffset: number;
  scrollRatio: number;
  currentPage: number;
  totalPages: number;
}

export interface BridgeReady {
  totalPages: number;
  chapterHeight: number;
  charCount: number;
  layoutMode: LayoutMode;
}

export type BridgeDirection = 'prev' | 'next';

export type ShortcutAction =
  | 'open'
  | 'close-tab'
  | 'next-tab'
  | 'prev-tab'
  | 'search'
  | 'toggle-sidebar'
  | 'bookmark'
  | 'font-inc'
  | 'font-dec'
  | 'fullscreen'
  | 'nav-back'
  | 'nav-forward';

/// Maps a key press (from either the shell window or the chapter frame) to a global action.
export function shortcutFromKey(
  key: string,
  ctrlOrMeta: boolean,
  shift: boolean,
  alt = false,
): ShortcutAction | null {
  if (key === 'F11') return 'fullscreen';
  if (!ctrlOrMeta && alt) {
    if (key === 'ArrowLeft') return 'nav-back';
    if (key === 'ArrowRight') return 'nav-forward';
    return null;
  }
  if (!ctrlOrMeta || alt) return null;
  const lower = key.toLowerCase();
  if (key === 'Tab') return shift ? 'prev-tab' : 'next-tab';
  if (lower === 'o') return 'open';
  if (lower === 'w') return 'close-tab';
  if (lower === 'f') return 'search';
  if (lower === 'b') return 'toggle-sidebar';
  if (lower === 'd') return 'bookmark';
  if (key === '=' || key === '+') return 'font-inc';
  if (key === '-') return 'font-dec';
  return null;
}

export type BridgeEvent =
  | ({ type: 'bridge:ready' } & BridgeReady)
  | ({ type: 'bridge:progress' } & BridgeProgress)
  | ({ type: 'bridge:selection' } & BridgeSelection)
  | { type: 'bridge:selection-cleared' }
  | { type: 'bridge:annotation-click'; annotationId: string; rect: Rect | null }
  | { type: 'bridge:navigate-internal'; href: string }
  | { type: 'bridge:navigate-external'; url: string }
  | { type: 'bridge:chapter-edge'; direction: BridgeDirection }
  | { type: 'bridge:shortcut'; key: string; ctrl: boolean; meta: boolean; shift: boolean; alt?: boolean }
  | { type: 'bridge:image-click'; src: string; alt: string }
  | { type: 'bridge:footnote-preview'; label: string; text: string; href: string; rect: Rect | null }
  | { type: 'bridge:dismiss' };

const EVENTS = new Set<BridgeEvent['type']>([
  'bridge:ready',
  'bridge:progress',
  'bridge:selection',
  'bridge:selection-cleared',
  'bridge:annotation-click',
  'bridge:navigate-internal',
  'bridge:navigate-external',
  'bridge:chapter-edge',
  'bridge:shortcut',
  'bridge:image-click',
  'bridge:footnote-preview',
  'bridge:dismiss',
]);

/// The address of a chapter frame: the protocol's, with what the bridge needs to know about
/// itself — which chapter it is, how to lay out, and which window framed it.
export function chapterUrl(
  origin: string,
  bookId: string,
  href: string,
  spineIndex: number,
  layout: LayoutMode,
): string {
  const path = href
    .split('/')
    .map(encodeURIComponent)
    .join('/');
  const parent = encodeURIComponent(window.location.origin);
  return `${origin}/book/${bookId}/raw/${path}?spine=${spineIndex}&layout=${layout}&parent=${parent}`;
}

/// Hands what a chapter frame says to `onEvent` — only what comes from that frame, on the
/// bridge's channel, from the origin the protocol serves the book from. Anything else that
/// reaches this window is not the frame's business and is dropped.
export function listenToBridge(
  frame: HTMLIFrameElement,
  protocolOrigin: string,
  onEvent: (event: BridgeEvent) => void,
): () => void {
  const listener = (message: MessageEvent<unknown>) => {
    if (message.origin !== protocolOrigin || message.source !== frame.contentWindow) return;
    const data = message.data;
    if (!data || typeof data !== 'object' || (data as { channel?: unknown }).channel !== BRIDGE_CHANNEL) {
      return;
    }
    const type = (data as { type?: unknown }).type;
    if (typeof type !== 'string' || !EVENTS.has(type as BridgeEvent['type'])) return;
    onEvent(data as BridgeEvent);
  };
  window.addEventListener('message', listener);
  return () => window.removeEventListener('message', listener);
}

/// Tells the chapter frame something, addressed to the protocol's origin and no other.
function send(frame: HTMLIFrameElement, protocolOrigin: string, message: Record<string, unknown>): void {
  frame.contentWindow?.postMessage({ channel: BRIDGE_CHANNEL, ...message }, protocolOrigin);
}

export const tellFrame = {
  applySettings: (frame: HTMLIFrameElement, origin: string, settings: ReaderSettings) =>
    send(frame, origin, { type: 'host:apply-settings', settings }),
  renderAnnotations: (frame: HTMLIFrameElement, origin: string, annotations: Annotation[]) =>
    send(frame, origin, { type: 'host:render-annotations', annotations }),
  jumpTo: (
    frame: HTMLIFrameElement,
    origin: string,
    target: {
      charOffset?: number;
      highlightLength?: number;
      fragment?: string;
      scrollRatio?: number;
    },
  ) => send(frame, origin, { type: 'host:jump-to', ...target }),
  turnPage: (frame: HTMLIFrameElement, origin: string, direction: BridgeDirection) =>
    send(frame, origin, { type: 'host:turn-page', direction }),
  clearSelection: (frame: HTMLIFrameElement, origin: string) =>
    send(frame, origin, { type: 'host:clear-selection' }),
};
