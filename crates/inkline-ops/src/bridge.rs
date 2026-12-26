//! The script Inkline injects into every rendered chapter: the chapter-frame side of the
//! reader bridge (docs/03 §4.2).

/// Source of the reader bridge that `InklineApp::render_chapter_html` injects with the
/// host's nonce.
///
/// The script is one function that runs in the sandboxed chapter frame. It lays the chapter
/// out (scrolled, or paginated in CSS columns), it addresses the chapter's text with the very
/// Unicode-scalar offsets `inkline_core::text` computes, it draws annotations as `mark`
/// elements without changing a character, and it talks to the host window over `postMessage`
/// on the channel `inkline-bridge-v1`.
///
/// It contains no `<script`, `</script` or `<!--`, so the HTML tokenizer cannot be led out of
/// the element it is in (see `SanitizedDocument::inject_script`).
pub const BRIDGE_SCRIPT: &str = r#"
/*
 * Inkline Reader Bridge, channel "inkline-bridge-v1" (docs/03 section 4.2).
 *
 * One script, running in the sandboxed chapter frame. It lays the chapter out (scrolled, or
 * paginated in CSS columns), addresses the chapter's text with the very offsets inkline-core
 * computes (docs/02 section 3), draws annotations as mark elements without changing a
 * character, and talks to the host window over postMessage.
 *
 * The URL says where the chapter came from and which window framed it:
 *   {protocol_origin}/book/{book_id}/raw/{epub_internal_path}?spine={index}&layout={mode}&parent={origin}
 */
(function () {
  'use strict';

  var CHANNEL = 'inkline-bridge-v1';
  var SVG_NS = 'http://www.w3.org/2000/svg';
  // The elements that start a new line in the text: inkline-core's list, SVG included.
  var LINE_BREAKERS = new Set([
    'address', 'article', 'aside', 'blockquote', 'body', 'br', 'caption', 'dd', 'details',
    'div', 'dl', 'dt', 'figcaption', 'figure', 'footer', 'h1', 'h2', 'h3', 'h4', 'h5', 'h6',
    'header', 'hgroup', 'hr', 'html', 'li', 'main', 'nav', 'ol', 'p', 'pre', 'section',
    'summary', 'table', 'tbody', 'td', 'tfoot', 'th', 'thead', 'tr', 'ul', 'svg'
  ]);
  // The palettes and font stacks ReaderTheme writes into a chapter, for settings that change
  // after it was rendered.
  var THEMES = {
    dark: { bg: '#16171A', fg: '#E4E6EB', muted: '#8E939E', link: '#5B8DEF', amber: 'rgba(245,180,65,.28)' },
    sepia: { bg: '#F6F1E5', fg: '#362E24', muted: '#7A6E5D', link: '#9E6B3B', amber: 'rgba(230,165,40,.30)' },
    light: { bg: '#FFFFFF', fg: '#1C1E21', muted: '#606770', link: '#2563EB', amber: 'rgba(253,224,71,.45)' }
  };
  var FONTS = {
    serif: '"Source Han Serif SC", "Noto Serif CJK SC", "Songti SC", SimSun, serif',
    sans: '"Source Han Sans SC", "Noto Sans CJK SC", "PingFang SC", "Microsoft YaHei", sans-serif',
    mono: '"Cascadia Mono", Consolas, "Courier New", monospace'
  };
  var COLORS = ['amber', 'blue', 'green', 'rose', 'slate'];
  var LAYOUT_CSS = [
    'a{color:var(--inkline-link,#5b8def)}',
    '::selection{background:rgba(91,141,239,.32)}',
    '.inkline-hl{color:inherit;background:var(--inkline-hl,rgba(245,180,65,.28));border-radius:2px;',
    'box-decoration-break:clone;-webkit-box-decoration-break:clone;cursor:pointer}',
    '.inkline-hl-amber{--inkline-hl:var(--inkline-hl-amber,rgba(245,180,65,.28))}',
    '.inkline-hl-blue{--inkline-hl:rgba(91,141,239,.34)}',
    '.inkline-hl-green{--inkline-hl:rgba(76,175,125,.34)}',
    '.inkline-hl-rose{--inkline-hl:rgba(239,106,143,.34)}',
    '.inkline-hl-slate{--inkline-hl:rgba(142,147,158,.38)}',
    '.inkline-search-hit{color:inherit;background:rgba(91,141,239,.36);border-radius:2px;',
    'padding:0 1px;box-decoration-break:clone;-webkit-box-decoration-break:clone;',
    'animation:inkline-hit-pulse 650ms ease-out 1}',
    '@keyframes inkline-hit-pulse{0%{background:rgba(91,141,239,.62)}100%{background:rgba(91,141,239,.36)}}',
    'img{cursor:zoom-in}',
    'a[href] img{cursor:pointer}',
    'html.inkline-paged{overflow:hidden!important;height:100%!important}',
    'html.inkline-paged body{height:100%!important;max-width:none!important;',
    'margin-top:0!important;margin-right:0!important;margin-bottom:0!important;',
    'padding-top:0!important;padding-right:0!important;padding-bottom:0!important;',
    'box-sizing:border-box!important;column-fill:auto;overflow:visible!important;',
    'transition:none!important;animation:none!important;overflow-anchor:none;overflow-wrap:break-word}',
    'html.inkline-paged img,html.inkline-paged svg,html.inkline-paged video,html.inkline-paged pre,',
    'html.inkline-paged tr,html.inkline-paged blockquote,html.inkline-paged figure{break-inside:avoid}',
    'html.inkline-paged pre{white-space:pre-wrap!important}',
    'html.inkline-paged table{max-width:100%!important}'
  ].join('');
  var PAGED_PROPERTIES = [
    'width', 'column-width', 'column-gap', 'padding-left', 'padding-right', 'margin-left'
  ];

  var doc = window.document;
  var html = doc.documentElement;
  var body = null;

  // ── Where the chapter came from, and which window framed it ──────────────────────────

  var query = {};
  try {
    new window.URLSearchParams(window.location.search).forEach(function (value, key) {
      query[key] = value;
    });
  } catch (ignored) {
    query = {};
  }
  var BOOK_ID = bookIdOf(window.location.pathname);
  var SPINE_INDEX = /^\d{1,6}$/.test(query.spine || '') ? Number(query.spine) : -1;
  var PARENT = parentOrigin();

  function bookIdOf(pathname) {
    try {
      var parts = String(pathname).split('/');
      var id = decodeURIComponent(parts[2] || '');
      return parts[1] === 'book' && /^[0-9a-fA-F]{64}$/.test(id) ? id.toLowerCase() : null;
    } catch (ignored) {
      return null;
    }
  }

  // The host's origin: our messages are addressed to it, and its messages are checked
  // against it. The host names it in the URL; the referrer is the next best thing.
  function parentOrigin() {
    var candidates = [query.parent, ''];
    try {
      candidates[1] = doc.referrer ? new window.URL(doc.referrer).origin : '';
    } catch (ignored) {
      candidates[1] = '';
    }
    for (var i = 0; i < candidates.length; i++) {
      if (/^(https?:|tauri:|asset:)\/\/[^/?#]+$/.test(candidates[i])) return candidates[i];
    }
    return '*';
  }

  var outbox = [];

  function post(type, payload) {
    var message = { channel: CHANNEL, type: type, bookId: BOOK_ID, spineIndex: SPINE_INDEX };
    for (var key in payload) message[key] = payload[key];
    outbox.push(message);
    if (outbox.length > 200) outbox.shift();
    try {
      window.parent.postMessage(message, PARENT);
    } catch (ignored) {
      // Nothing can be done about a parent that will not listen.
    }
  }

  // ── Addressing: the text of the chapter, and which character is where ────────────────
  //
  // inkline-core's rules, character for character (docs/02 section 3): text inside body
  // only, with title, style, desc, defs and this script contributing nothing; outside pre,
  // runs of ASCII whitespace collapse to one space, which is dropped at the start of the text
  // and next to a line break; line-breaking elements emit one "\n" when entered and one when
  // left, and consecutive breaks collapse; every character counts once, whatever its width.

  var chars = [];      // chars[i]: the i-th character of the text, one Unicode scalar
  var itemNode = [];   // itemNode[i]: the Text node carrying character i
  var itemStart = [];  // itemStart[i]: its UTF-16 offset where character i starts
  var itemEnd = [];    // itemEnd[i]: its UTF-16 offset where character i ends; equal to the
                       // start when the character stands for collapsed whitespace or a break

  function isSpace(code) {
    return code === 32 || (code >= 9 && code <= 13 && code !== 11);
  }

  function nameOf(node) {
    return String(node.localName || node.nodeName || '').toLowerCase();
  }

  function hidesText(node, name) {
    if (name === 'title' || name === 'style' || name === 'script') return true;
    return node.namespaceURI === SVG_NS && (name === 'desc' || name === 'defs');
  }

  function buildIndex() {
    chars = [];
    itemNode = [];
    itemStart = [];
    itemEnd = [];
    if (!body) return;
    // Whitespace waiting to become one space; the space goes where the run starts.
    var pending = null;
    var preDepth = 0;

    function push(node, start, end, ch) {
      itemNode.push(node);
      itemStart.push(start);
      itemEnd.push(end);
      chars.push(ch);
    }

    function lineBreak() {
      pending = null;
      var last = chars.length - 1;
      if (last >= 0 && chars[last] !== '\n') push(itemNode[last], itemEnd[last], itemEnd[last], '\n');
    }

    function readTextNode(node) {
      var data = node.data;
      var at = 0;
      for (var ch of data) {
        var width = ch.length;
        if (preDepth === 0 && width === 1 && isSpace(ch.charCodeAt(0))) {
          if (!pending) pending = { node: node, start: at };
          at += 1;
          continue;
        }
        if (pending && chars.length > 0 && chars[chars.length - 1] !== '\n') {
          push(pending.node, pending.start, pending.start, ' ');
        }
        pending = null;
        push(node, at, at + width, ch);
        at += width;
      }
    }

    // Enter and leave events come from an explicit stack, so deep nesting cannot overflow.
    var stack = [{ node: body, leaving: false }];
    while (stack.length > 0) {
      var frame = stack.pop();
      var node = frame.node;
      if (frame.leaving) {
        if (nameOf(node) === 'pre') preDepth -= 1;
        if (LINE_BREAKERS.has(nameOf(node))) lineBreak();
        continue;
      }
      if (node.nodeType === 3) {
        readTextNode(node);
        continue;
      }
      if (node.nodeType !== 1) continue;
      var name = nameOf(node);
      if (hidesText(node, name)) continue;
      if (LINE_BREAKERS.has(name)) lineBreak();
      if (name === 'pre') preDepth += 1;
      stack.push({ node: node, leaving: true });
      for (var child = node.lastChild; child; child = child.previousSibling) {
        stack.push({ node: child, leaving: false });
      }
    }
    // Whitespace at either end of the finished text is not part of it. Nothing can be left at
    // the start — a break or a space is only ever written after a character.
    while (chars.length > 0 && chars[chars.length - 1].length === 1 && isSpace(chars[chars.length - 1].charCodeAt(0))) {
      chars.pop();
      itemNode.pop();
      itemStart.pop();
      itemEnd.pop();
    }
  }

  function pointBefore(index) {
    if (index < chars.length) return { node: itemNode[index], offset: itemStart[index] };
    var last = chars.length - 1;
    return { node: itemNode[last], offset: itemEnd[last] };
  }

  // The point just past character index - 1: the end of the last character before `index`
  // that has a width of its own. A break or a collapsed space has none, and the point before
  // the next character may already be the start of another node, which is not to be taken.
  function pointAfter(index) {
    for (var i = Math.min(index, chars.length) - 1; i >= 0; i--) {
      if (itemEnd[i] > itemStart[i]) return { node: itemNode[i], offset: itemEnd[i] };
    }
    return pointBefore(index);
  }

  var probe = null;

  // The character offset of a DOM point: how many characters start before it. Start points
  // are in document order, so a binary search finds the first one that is not before it.
  function offsetOfPoint(node, offset) {
    if (chars.length === 0) return 0;
    var low = 0;
    var high = chars.length;
    while (low < high) {
      var middle = (low + high) >>> 1;
      try {
        probe.setStart(itemNode[middle], itemStart[middle]);
        probe.setEnd(itemNode[middle], itemStart[middle]);
        // -1: the point is before that character starts, 0: at its start, 1: after it. A
        // character that starts exactly at the point is not before it.
        if (probe.comparePoint(node, offset) <= 0) high = middle;
        else low = middle + 1;
      } catch (ignored) {
        return -1;
      }
    }
    return low;
  }

  function sliceText(start, end) {
    return chars.slice(start, end).join('');
  }

  function sameAt(quote, index) {
    if (index + quote.length > chars.length) return false;
    for (var i = 0; i < quote.length; i++) {
      if (chars[index + i] !== quote[i]) return false;
    }
    return true;
  }

  // How many characters two strings share at their end, and at their start.
  function sharedSuffix(a, b) {
    var count = 0;
    while (count < a.length && count < b.length && a[a.length - 1 - count] === b[b.length - 1 - count]) count += 1;
    return count;
  }

  function sharedPrefix(a, b) {
    var count = 0;
    while (count < a.length && count < b.length && a[count] === b[count]) count += 1;
    return count;
  }

  function isOffset(value) {
    return typeof value === 'number' && isFinite(value) && value >= 0 && value <= chars.length && Math.floor(value) === value;
  }

  // Where an annotation belongs (docs/02 section 5): the saved range when its characters are
  // still the quote; otherwise the quote is looked for within 200 characters of where it was,
  // and the occurrence whose surroundings best match the saved context is taken.
  function locate(annotation) {
    if (!annotation || typeof annotation.quote_exact !== 'string' || annotation.quote_exact === '') return null;
    var quote = Array.from(annotation.quote_exact);
    var start = annotation.start_char;
    var end = annotation.end_char;
    if (isOffset(start) && isOffset(end) && end - start === quote.length && sameAt(quote, start)) {
      return { start: start, end: end };
    }
    var wanted = isOffset(start) ? start : 0;
    var prefix = Array.from(typeof annotation.quote_prefix === 'string' ? annotation.quote_prefix : '');
    var suffix = Array.from(typeof annotation.quote_suffix === 'string' ? annotation.quote_suffix : '');
    var best = -1;
    var bestContext = -1;
    var bestDistance = 0;
    var last = Math.min(chars.length, wanted + 200);
    for (var at = Math.max(0, wanted - 200); at <= last; at++) {
      if (!sameAt(quote, at)) continue;
      var context = sharedSuffix(prefix, chars.slice(Math.max(0, at - prefix.length), at));
      context += sharedPrefix(suffix, chars.slice(at + quote.length, at + quote.length + suffix.length));
      var distance = Math.abs(at - wanted);
      if (context > bestContext || (context === bestContext && distance < bestDistance)) {
        best = at;
        bestContext = context;
        bestDistance = distance;
      }
    }
    return best < 0 ? null : { start: best, end: best + quote.length };
  }

  // ── Annotations as marks ─────────────────────────────────────────────────────────────

  function makeMark(annotation) {
    var mark = doc.createElement('mark');
    var color = COLORS.indexOf(annotation.color) >= 0 ? annotation.color : 'amber';
    mark.className = 'inkline-hl inkline-hl-' + color;
    mark.setAttribute('data-annotation-id', String(annotation.id));
    mark.setAttribute('data-inkline-color', color);
    return mark;
  }

  function clearMarks() {
    var marks = doc.querySelectorAll('mark.inkline-hl');
    for (var i = 0; i < marks.length; i++) {
      var mark = marks[i];
      while (mark.firstChild) mark.parentNode.insertBefore(mark.firstChild, mark);
      mark.parentNode.removeChild(mark);
    }
    if (marks.length > 0) {
      doc.body.normalize();
      buildIndex();
    }
  }

  // Whether a text node of a range may be wrapped. Text inside a stylesheet, a title or the
  // like is never part of a quote and has to stay exactly where it is; and outside pre a
  // blank node would only become a stray mark that marks nothing.
  function wrappable(node, root) {
    var pre = false;
    for (var parent = node.parentNode; parent && parent !== root; parent = parent.parentNode) {
      var name = nameOf(parent);
      if (hidesText(parent, name)) return false;
      if (name === 'pre') pre = true;
    }
    if (pre) return true;
    for (var ch of node.data) {
      if (ch.length !== 1 || !isSpace(ch.charCodeAt(0))) return true;
    }
    return false;
  }

  // Every Text node from one point to another goes into a wrapper element of its own, so that
  // a range across paragraphs or inline elements leaves the tree intact — never surroundContents.
  // Both points are on text, and every node between them is whole by now.
  function wrapSpan(from, to, makeWrapper) {
    var walker = doc.createTreeWalker(body, 4 /* NodeFilter.SHOW_TEXT */);
    // The walk starts at the node the range starts in, which is the first candidate itself.
    walker.currentNode = from.node;
    for (var node = from.node; node; node = walker.nextNode()) {
      // Past the end: the node that ends the range comes before this one.
      if (node !== to.node && (node.compareDocumentPosition(to.node) & 2 /* Node.DOCUMENT_POSITION_PRECEDING */)) break;
      // A node that the range only touches at its start, or at its end, is not part of it.
      var startsIn = node === from.node ? from.offset === 0 : !(node.compareDocumentPosition(from.node) & 4 /* Node.DOCUMENT_POSITION_FOLLOWING */);
      var endsIn = node !== to.node || to.offset === node.data.length;
      if (!startsIn || !endsIn || node.data.length === 0 || !wrappable(node, body)) continue;
      var wrapper = makeWrapper();
      node.replaceWith(wrapper);
      wrapper.appendChild(node);
    }
  }

  function splitByCuts(cuts) {
    var pieces = new Map();
    cuts.forEach(function (offsets, node) {
      var made = [];
      var length = node.data.length;
      // From the end backwards, so that the cuts still to come stay where they were.
      offsets.sort(function (a, b) { return b - a; });
      for (var k = 0; k < offsets.length; k++) {
        var right = node.splitText(offsets[k]);
        made.push({ node: right, from: offsets[k], to: k === 0 ? length : offsets[k - 1] });
      }
      made.reverse();
      pieces.set(node, [{ node: node, from: 0, to: offsets[offsets.length - 1] }].concat(made));
    });
    return pieces;
  }

  // A cut that makes a difference: the two ends of a node are pieces of their own already.
  function addCut(cuts, node, offset) {
    if (offset === 0 || offset === node.data.length) return;
    var offsets = cuts.get(node);
    if (!offsets) cuts.set(node, (offsets = []));
    if (offsets.indexOf(offset) < 0) offsets.push(offset);
  }

  // A point given on a node as it was, on the pieces the node was cut into: the start of the
  // piece that begins there, or the end of the one that stops there. A point past the node's
  // end or before its start needs no cut: it is the end of the last piece, the start of the
  // first.
  function pointOnPieces(pieces, node, offset, atStart) {
    var whole = pieces.get(node);
    if (!whole) return { node: node, offset: offset };
    for (var i = 0; i < whole.length; i++) {
      if ((atStart ? whole[i].from : whole[i].to) === offset) {
        return { node: whole[i].node, offset: atStart ? 0 : whole[i].node.data.length };
      }
    }
    var edge = whole[atStart ? whole.length - 1 : 0];
    return { node: edge.node, offset: atStart ? edge.node.data.length : 0 };
  }

  var transientTimer = 0;

  function makeTransientSpan() {
    var span = doc.createElement('span');
    span.className = 'inkline-search-hit';
    span.setAttribute('data-inkline-transient', '1');
    return span;
  }

  function clearTransient() {
    if (transientTimer) {
      window.clearTimeout(transientTimer);
      transientTimer = 0;
    }
    var spans = doc.querySelectorAll('span[data-inkline-transient="1"]');
    if (spans.length === 0) return;
    for (var i = 0; i < spans.length; i++) {
      var span = spans[i];
      while (span.firstChild) span.parentNode.insertBefore(span.firstChild, span);
      span.parentNode.removeChild(span);
    }
    if (body) body.normalize();
    buildIndex();
  }

  // Temporarily highlights a search match across text nodes without affecting permanent marks
  // or changing a single character of the normalized chapter text.
  function highlightTransient(start, length) {
    clearTransient();
    var validLength = typeof length === 'number' && isFinite(length) && Math.floor(length) === length && length >= 1 && length <= 256;
    if (!validLength || !isOffset(start) || chars.length === 0 || start >= chars.length) return;
    var end = Math.min(chars.length, start + length);
    if (end <= start) return;
    var from = pointBefore(start);
    var to = pointAfter(end);
    var cuts = new Map();
    addCut(cuts, from.node, from.offset);
    addCut(cuts, to.node, to.offset);
    var pieces = splitByCuts(cuts);
    wrapSpan(
      pointOnPieces(pieces, from.node, from.offset, true),
      pointOnPieces(pieces, to.node, to.offset, false),
      makeTransientSpan
    );
    buildIndex();
    transientTimer = window.setTimeout(clearTransient, 2600);
  }

  // Every annotation is cut out before anything is wrapped. All the Text nodes are split at
  // every boundary first, so that each piece is a whole node by the time it goes into its
  // mark: nothing depends on how an engine carries a live range across a split or a move.
  function renderAnnotations(list) {
    clearTransient();
    clearMarks();
    buildIndex();
    if (!Array.isArray(list) || list.length === 0) return;
    // Where every annotation starts and ends, and where that has a Text node be cut.
    var spans = [];
    var cuts = new Map();       // Text node -> the offsets to cut it at
    for (var i = 0; i < list.length; i++) {
      var at = locate(list[i]);
      if (!at) continue;
      var from = pointBefore(at.start);
      var to = pointAfter(at.end);
      spans.push({ from: from, to: to, annotation: list[i] });
      addCut(cuts, from.node, from.offset);
      addCut(cuts, to.node, to.offset);
    }
    var pieces = splitByCuts(cuts);
    for (i = 0; i < spans.length; i++) {
      var span = spans[i];
      wrapSpan(
        pointOnPieces(pieces, span.from.node, span.from.offset, true),
        pointOnPieces(pieces, span.to.node, span.to.offset, false),
        (function (ann) { return function () { return makeMark(ann); }; })(span.annotation)
      );
    }
    // The pieces are new nodes: the addresses are built again against them.
    buildIndex();
    scheduleProgress();
  }

  // ── Layout: scrolled, or paginated in columns ────────────────────────────────────────
  //
  // Paginated, the body is one row of CSS columns exactly one page wide, and a page is shown
  // by pulling the row to the left. The gap between columns hides the neighbouring pages.

  var layoutMode = 'scrolled';
  var maxWidth = 0;      // the widest text column, in px: the reader's limit in ch
  var margin = 24;       // the theme's page margin
  var paged = false;
  var readySent = false;
  var page = 0;
  var pages = 1;
  var columnWidth = 0;
  var columnGap = 0;
  var inset = 0;         // where the first column starts: the page margin
  var raf = window.requestAnimationFrame || function (task) { return window.setTimeout(task, 16); };
  var relayoutQueued = false;
  var progressTimer = 0;
  var geometry = null;

  function widthOfZero() {
    var span = doc.createElement('span');
    span.textContent = '0';
    span.style.cssText = 'position:absolute;visibility:hidden;white-space:pre;font:inherit';
    body.appendChild(span);
    var width = span.getBoundingClientRect().width;
    span.parentNode.removeChild(span);
    return width > 0 ? width : 9;
  }

  function rectOfItem(index) {
    geometry.setStart(itemNode[index], itemStart[index]);
    geometry.setEnd(itemNode[index], itemStart[index]);
    return geometry.getBoundingClientRect();
  }

  // The first character at or past a position: by x when paginated, by y when scrolled.
  // Reading order never turns back, so the positions are sorted and a binary search applies.
  function firstCharacterAt(past) {
    var low = 0;
    var high = chars.length;
    while (low < high) {
      var middle = (low + high) >>> 1;
      var rect = rectOfItem(middle);
      var at = paged ? rect.left + page * (columnWidth + columnGap) : rect.top + window.scrollY;
      if (at < past) low = middle + 1;
      else high = middle;
    }
    return low;
  }

  // The offset of the first character the reader sees.
  function currentPosition() {
    if (chars.length === 0) return 0;
    var first = paged ? firstCharacterAt(inset + page * (columnWidth + columnGap) - 1) : firstCharacterAt(window.scrollY + 1);
    return Math.min(first, chars.length - 1);
  }

  // The column a character is in, counted from the first, and the page that stands for.
  function columnOf(index) {
    var rect = rectOfItem(index);
    var x = rect.left - body.getBoundingClientRect().left - inset + page * (columnWidth + columnGap);
    return Math.max(0, Math.floor(x / (columnWidth + columnGap)));
  }

  function goToPage(next) {
    page = Math.max(0, Math.min(pages - 1, next));
    body.style.setProperty('margin-left', (-page * (columnWidth + columnGap)) + 'px', 'important');
    scheduleProgress();
  }

  function goToOffset(offset) {
    if (chars.length === 0 || typeof offset !== 'number' || !isFinite(offset)) return;
    var index = Math.max(0, Math.min(chars.length - 1, Math.round(offset)));
    if (paged) {
      goToPage(columnOf(index));
      return;
    }
    var y = rectOfItem(index).top + window.scrollY - margin;
    window.scrollTo(0, Math.max(0, y));
    scheduleProgress();
  }

  function findFragmentTarget(fragment) {
    var id = fragment;
    try {
      id = decodeURIComponent(fragment);
    } catch (ignored) {
      id = fragment;
    }
    var target = doc.getElementById(id);
    if (!target) {
      var escaped = window.CSS && window.CSS.escape ? window.CSS.escape(id) : id.replace(/["\\\]]/g, '\\$&');
      try {
        target = doc.querySelector('[name="' + escaped + '"]');
      } catch (ignored) {
        target = null;
      }
    }
    return target;
  }

  function goToFragment(fragment) {
    var target = findFragmentTarget(fragment);
    if (!target) return;
    if (paged) {
      goToPage(Math.floor(columnOfPoint(target.getBoundingClientRect().left)));
    } else {
      var y = target.getBoundingClientRect().top + window.scrollY - margin;
      window.scrollTo(0, Math.max(0, y));
      scheduleProgress();
    }
  }

  // The column a point at x lies in, x counted from the left edge of the body.
  function columnOfPoint(x) {
    return Math.max(0, Math.floor((x - body.getBoundingClientRect().left - inset + page * (columnWidth + columnGap)) / (columnWidth + columnGap)));
  }

  function relayout() {
    if (!body) return;
    var keep = currentPosition();
    paged = layoutMode === 'paginated';
    html.classList.toggle('inkline-paged', paged);
    if (!paged) {
      for (var i = 0; i < PAGED_PROPERTIES.length; i++) body.style.removeProperty(PAGED_PROPERTIES[i]);
      page = 0;
      pages = 1;
    } else {
      var viewWidth = html.clientWidth || window.innerWidth;
      columnWidth = Math.floor(Math.max(160, Math.min(maxWidth > 0 ? maxWidth : viewWidth, viewWidth - 2 * margin)));
      inset = Math.max(0, Math.floor((viewWidth - columnWidth) / 2));
      columnGap = Math.ceil(Math.max(inset, viewWidth - columnWidth - inset));
      body.style.setProperty('width', (inset + columnWidth) + 'px', 'important');
      body.style.setProperty('padding-left', inset + 'px', 'important');
      body.style.setProperty('padding-right', '0px', 'important');
      body.style.setProperty('column-width', columnWidth + 'px', 'important');
      body.style.setProperty('column-gap', columnGap + 'px', 'important');
      body.style.setProperty('margin-left', '0px', 'important');
      page = 0;
      // Measured unshifted, from the left edge of the first column. Whatever is left of the
      // trailing gap, that quotient rounds up to the page count exactly.
      var total = body.scrollWidth - inset;
      pages = Math.max(1, Math.ceil(total / (columnWidth + columnGap)));
      // Text is not everything: something unwrapped may fill a page past the last character.
      if (chars.length > 0) pages = Math.max(pages, columnOf(chars.length - 1) + 1);
    }
    goToOffset(keep);
    if (!readySent) {
      readySent = true;
      post('bridge:ready', {
        totalPages: pages,
        chapterHeight: paged ? html.clientHeight : html.scrollHeight,
        charCount: chars.length,
        layoutMode: layoutMode
      });
    } else {
      reportProgress();
    }
  }

  function requestRelayout() {
    if (relayoutQueued) return;
    relayoutQueued = true;
    raf(function () {
      relayoutQueued = false;
      relayout();
    });
  }

  function reportProgress() {
    progressTimer = 0;
    var ratio;
    if (paged) {
      ratio = pages > 1 ? page / (pages - 1) : 0;
    } else {
      var scrollable = html.scrollHeight - html.clientHeight;
      ratio = scrollable > 0 ? Math.min(1, Math.max(0, window.scrollY / scrollable)) : 0;
    }
    post('bridge:progress', {
      charOffset: currentPosition(),
      scrollRatio: ratio,
      currentPage: page,
      totalPages: pages
    });
  }

  // Progress goes up at most once every 400 ms.
  function scheduleProgress() {
    if (!progressTimer) progressTimer = window.setTimeout(reportProgress, 400);
  }

  // A page or a screenful further, or — at the edge of the chapter — word to the host.
  function turn(direction) {
    var ahead = direction === 'next';
    if (paged) {
      if (ahead ? page >= pages - 1 : page <= 0) {
        post('bridge:chapter-edge', { direction: direction });
        return;
      }
      goToPage(page + (ahead ? 1 : -1));
      return;
    }
    var top = window.scrollY;
    var step = Math.max(1, Math.floor(html.clientHeight * 0.9));
    var bottom = html.scrollHeight - html.clientHeight;
    if (ahead ? top >= bottom - 1 : top <= 0) {
      post('bridge:chapter-edge', { direction: direction });
      return;
    }
    window.scrollTo(0, ahead ? Math.min(bottom, top + step) : Math.max(0, top - step));
    scheduleProgress();
  }

  // ── Settings, as they change ─────────────────────────────────────────────────────────

  function applySettings(settings) {
    if (!settings || typeof settings !== 'object') return;
    var theme = THEMES[settings.theme];
    if (theme) {
      var root = html.style;
      root.setProperty('--inkline-bg', theme.bg);
      root.setProperty('--inkline-fg', theme.fg);
      root.setProperty('--inkline-fg-muted', theme.muted);
      root.setProperty('--inkline-link', theme.link);
      root.setProperty('--inkline-hl-amber', theme.amber);
      root.setProperty('background', theme.bg, 'important');
      body.style.setProperty('background-color', theme.bg, 'important');
      body.style.setProperty('color', theme.fg, 'important');
    }
    if (FONTS[settings.font_family]) body.style.setProperty('font-family', FONTS[settings.font_family], 'important');
    if (between(settings.font_size_px, 8, 96)) body.style.setProperty('font-size', settings.font_size_px + 'px', 'important');
    if (between(settings.line_height, 0.8, 4)) body.style.setProperty('line-height', String(settings.line_height), 'important');
    if (between(settings.max_width_ch, 20, 200)) {
      maxWidth = settings.max_width_ch * widthOfZero();
      body.style.setProperty('max-width', settings.max_width_ch + 'ch', 'important');
    }
    if (settings.layout_mode === 'paginated' || settings.layout_mode === 'scrolled') layoutMode = settings.layout_mode;
    relayout();
  }

  function between(value, low, high) {
    return typeof value === 'number' && isFinite(value) && value >= low && value <= high;
  }

  // ── What the reader does ─────────────────────────────────────────────────────────────

  function rectOf(rect) {
    if (!rect) return null;
    return {
      left: Math.round(rect.left), top: Math.round(rect.top), right: Math.round(rect.right),
      bottom: Math.round(rect.bottom), width: Math.round(rect.width), height: Math.round(rect.height)
    };
  }

  var selectionOpen = false;

  // A selection as the anchor of an annotation: its range in the text, the quote, and 32
  // characters of context on either side. Trimmed, because that is how the quote is stored.
  function reportSelection() {
    var selection = window.getSelection();
    var range = selection && selection.rangeCount > 0 ? selection.getRangeAt(0) : null;
    if (!range || range.collapsed) {
      if (selectionOpen) {
        selectionOpen = false;
        post('bridge:selection-cleared', {});
      }
      return;
    }
    var start = offsetOfPoint(range.startContainer, range.startOffset);
    var end = offsetOfPoint(range.endContainer, range.endOffset);
    if (start >= 0 && end > start) {
      while (start < end && chars[start].length === 1 && isSpace(chars[start].charCodeAt(0))) start += 1;
      while (end > start && chars[end - 1].length === 1 && isSpace(chars[end - 1].charCodeAt(0))) end -= 1;
    }
    if (start < 0 || end <= start) {
      if (selectionOpen) {
        selectionOpen = false;
        post('bridge:selection-cleared', {});
      }
      return;
    }
    selectionOpen = true;
    post('bridge:selection', {
      startChar: start,
      endChar: end,
      quoteExact: sliceText(start, end),
      quotePrefix: sliceText(Math.max(0, start - 32), start),
      quoteSuffix: sliceText(end, Math.min(chars.length, end + 32)),
      rect: rectOf(range.getBoundingClientRect())
    });
  }

  function jumpTo(data) {
    clearTransient();
    if (typeof data.charOffset === 'number') {
      if (typeof data.highlightLength === 'number') {
        highlightTransient(Math.round(data.charOffset), data.highlightLength);
      }
      goToOffset(data.charOffset);
    } else if (typeof data.fragment === 'string' && data.fragment) {
      goToFragment(data.fragment);
    } else if (typeof data.scrollRatio === 'number' && isFinite(data.scrollRatio)) {
      var ratio = Math.max(0, Math.min(1, data.scrollRatio));
      if (paged) goToPage(Math.round(ratio * (pages - 1)));
      else window.scrollTo(0, Math.round(ratio * (html.scrollHeight - html.clientHeight)));
    }
    scheduleProgress();
  }

  function onMessage(event) {
    var data = event.data;
    if (!data || typeof data !== 'object' || data.channel !== CHANNEL || typeof data.type !== 'string') return;
    // Only the window that framed this chapter, and only from the origin it named.
    if (event.source !== window.parent) return;
    if (PARENT !== '*' && event.origin !== PARENT) return;
    try {
      if (data.type === 'host:apply-settings') applySettings(data.settings);
      else if (data.type === 'host:render-annotations') renderAnnotations(Array.isArray(data.annotations) ? data.annotations : []);
      else if (data.type === 'host:jump-to') jumpTo(data);
      else if (data.type === 'host:turn-page' && (data.direction === 'prev' || data.direction === 'next')) turn(data.direction);
      else if (data.type === 'host:clear-selection') {
        var sel = window.getSelection();
        if (sel) sel.removeAllRanges();
        selectionOpen = false;
      }
    } catch (ignored) {
      // An instruction that cannot be followed changes nothing.
    }
  }

  var wheelCarry = 0;
  var wheelTurnedAt = 0;

  // A wheel turns pages when the chapter is paginated: a notch's worth of wheel movement
  // is a page, and the movement after a turn is left to settle.
  function onWheel(event) {
    if (!paged) return;
    event.preventDefault();
    var now = Date.now();
    if (now - wheelTurnedAt < 200) return;
    wheelCarry += Math.abs(event.deltaX) > Math.abs(event.deltaY) ? event.deltaX : event.deltaY;
    if (Math.abs(wheelCarry) < 50) return;
    turn(wheelCarry > 0 ? 'next' : 'prev');
    wheelCarry = 0;
    wheelTurnedAt = now;
  }

  var FOOTNOTE_ID_RE = /^(fn|ftn|note|endnote|footnote|ref)[-_]?\d+/i;
  var FOOTNOTE_CLASS_RE = /\b(footnote|noteref|endnote)\b/i;
  var MAX_FOOTNOTE_CHARS = 1200;

  function epubTypeTokens(el) {
    if (!el || !el.getAttribute) return '';
    return String(el.getAttribute('epub:type') || el.getAttribute('type') || '').toLowerCase();
  }

  function roleToken(el) {
    if (!el || !el.getAttribute) return '';
    return String(el.getAttribute('role') || '').toLowerCase();
  }

  function collapsePreviewText(raw) {
    var out = '';
    var pending = false;
    for (var ch of String(raw || '')) {
      var code = ch.charCodeAt(0);
      if (ch.length === 1 && isSpace(code)) {
        pending = out.length > 0;
        continue;
      }
      if (pending) {
        out += ' ';
        pending = false;
      }
      out += ch;
    }
    if (!out) return '';
    var scalars = Array.from(out);
    return scalars.length > MAX_FOOTNOTE_CHARS
      ? scalars.slice(0, MAX_FOOTNOTE_CHARS).join('') + '…'
      : out;
  }

  // Recognizes a same-chapter footnote link and extracts its plain text preview (up to 1200
  // Unicode scalars). Returns null for cross-chapter links or ordinary anchors.
  function extractFootnotePreview(link) {
    var rawHref = link.getAttribute('href') || link.href || '';
    if (!rawHref) return null;
    var url;
    try {
      url = new window.URL(rawHref, window.location.href);
    } catch (ignored) {
      return null;
    }
    if (
      url.origin !== window.location.origin ||
      url.pathname !== window.location.pathname ||
      !url.hash ||
      url.hash.length <= 1
    ) {
      return null;
    }
    var fragment = url.hash.slice(1);
    var decodedId = fragment;
    try {
      decodedId = decodeURIComponent(fragment);
    } catch (ignored) {
      decodedId = fragment;
    }
    var target = findFragmentTarget(fragment);
    if (!target) return null;

    var linkType = epubTypeTokens(link);
    var linkRole = roleToken(link);
    var linkClass = typeof link.className === 'string' ? link.className : '';
    var targetType = epubTypeTokens(target);
    var targetRole = roleToken(target);
    var isFootnote =
      linkType.indexOf('noteref') >= 0 ||
      linkRole === 'doc-noteref' ||
      FOOTNOTE_CLASS_RE.test(linkClass) ||
      targetType.indexOf('footnote') >= 0 ||
      targetType.indexOf('endnote') >= 0 ||
      targetType.indexOf('rearnote') >= 0 ||
      targetRole === 'doc-footnote' ||
      targetRole === 'doc-endnote' ||
      FOOTNOTE_ID_RE.test(decodedId);
    if (!isFootnote) return null;

    var text = collapsePreviewText(target.textContent);
    if (!text) return null;
    var label = collapsePreviewText(link.textContent);
    return { label: label, text: text, href: link.href };
  }

  function onClick(event) {
    var target = event.target;
    if (!target || !target.closest) return;
    clearTransient();
    var mark = target.closest('mark.inkline-hl');
    if (mark) {
      post('bridge:annotation-click', {
        annotationId: mark.getAttribute('data-annotation-id'),
        rect: rectOf(mark.getBoundingClientRect())
      });
      return;
    }
    var link = target.closest('a[href]');
    if (link) {
      // Where a link leads is the host's decision; this frame never navigates on its own.
      event.preventDefault();
      if (link.hasAttribute('data-inkline-external')) {
        post('bridge:navigate-external', { url: link.href });
      } else {
        var preview = extractFootnotePreview(link);
        if (preview) {
          post('bridge:footnote-preview', {
            label: preview.label,
            text: preview.text,
            href: preview.href,
            rect: rectOf(link.getBoundingClientRect())
          });
        } else {
          post('bridge:navigate-internal', { href: link.href });
        }
      }
      return;
    }
    var img = target.closest('img');
    if (img) {
      var src = img.currentSrc || img.src || '';
      if (src) {
        event.preventDefault();
        post('bridge:image-click', { src: src, alt: img.alt || '' });
      }
      return;
    }
    post('bridge:dismiss', {});
  }

  function onKeyDown(event) {
    if (event.defaultPrevented) return;
    var control = event.ctrlKey || event.metaKey;
    var key = event.key;
    if (!control && event.altKey && (key === 'ArrowLeft' || key === 'ArrowRight')) {
      event.preventDefault();
      post('bridge:shortcut', {
        key: key,
        ctrl: false,
        meta: false,
        shift: !!event.shiftKey,
        alt: true
      });
      return;
    }
    if (event.altKey) return;
    if (key === 'Escape') {
      post('bridge:dismiss', {});
      return;
    }
    var lower = String(key || '').toLowerCase();
    if (
      key === 'F11' ||
      (control && (
        lower === 'o' || lower === 'w' || lower === 'f' || lower === 'b' || lower === 'd' ||
        key === 'Tab' || key === '=' || key === '+' || key === '-'
      ))
    ) {
      event.preventDefault();
      post('bridge:shortcut', {
        key: key,
        ctrl: !!event.ctrlKey,
        meta: !!event.metaKey,
        shift: !!event.shiftKey,
        alt: false
      });
      return;
    }
    if (control) return;
    if (key === 'ArrowRight' || key === 'PageDown' || key === ' ') {
      event.preventDefault();
      turn(event.shiftKey ? 'prev' : 'next');
    } else if (key === 'ArrowLeft' || key === 'PageUp') {
      event.preventDefault();
      turn('prev');
    }
  }

  function init() {
    html = doc.documentElement;
    body = doc.body;
    if (!html || !body) return;
    probe = doc.createRange();
    geometry = doc.createRange();
    var style = doc.createElement('style');
    style.id = 'inkline-layout';
    style.textContent = LAYOUT_CSS;
    (doc.head || html).appendChild(style);
    if (history.scrollRestoration) history.scrollRestoration = 'manual';
    if (query.layout === 'paginated' || query.layout === 'scrolled') layoutMode = query.layout;
    maxWidth = parseFloat(window.getComputedStyle(body).maxWidth) || 0;
    margin = parseFloat(window.getComputedStyle(body).paddingLeft) || 24;

    buildIndex();
    window.addEventListener('message', onMessage);
    window.addEventListener('scroll', scheduleProgress, { passive: true });
    window.addEventListener('resize', requestRelayout);
    doc.addEventListener('wheel', onWheel, { passive: false });
    doc.addEventListener('click', onClick);
    doc.addEventListener('keydown', onKeyDown);
    doc.addEventListener('pointerup', function () { window.setTimeout(reportSelection, 0); });
    doc.addEventListener('keyup', function () { window.setTimeout(reportSelection, 0); });
    if (window.ResizeObserver) new window.ResizeObserver(requestRelayout).observe(html);
    if (doc.fonts && doc.fonts.ready && doc.fonts.ready.then) doc.fonts.ready.then(requestRelayout);
    relayout();
    reportProgress();

    window.__inklineBridge = {
      text: function () { return chars.join(''); },
      offsetOfPoint: offsetOfPoint,
      pointBefore: pointBefore,
      locate: locate,
      renderAnnotations: renderAnnotations,
      clearMarks: clearMarks,
      clearTransient: clearTransient,
      markCount: function () { return doc.querySelectorAll('mark.inkline-hl').length; },
      transientCount: function () { return doc.querySelectorAll('span[data-inkline-transient="1"]').length; },
      sent: outbox
    };
  }

  if (doc.readyState === 'loading') doc.addEventListener('DOMContentLoaded', init);
  else init();
})();
"#;
