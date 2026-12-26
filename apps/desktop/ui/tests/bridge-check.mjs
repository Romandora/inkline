// Checks the reader bridge against chapters Inkline rendered. In a real DOM the text the
// bridge reads must be the text inkline-core extracted, character for character, and its
// addresses must hold up from either side.
//
// inkline-ops' tests run this:
//
//   node bridge-check.mjs <directory of N.html / N.txt pairs>
//
// It needs the ui's own `jsdom`. jsdom has no layout and no Text.splitText, so the two are
// stood in for: empty geometry, and a splitText that goes through Range.insertNode, which
// makes jsdom move the other live ranges the way the DOM standard says.

import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { JSDOM, VirtualConsole } from 'jsdom';

const CHANNEL = 'inkline-bridge-v1';
const BOOK = '0123456789abcdef'.repeat(4);
const HOST = 'http://tauri.localhost';

class Check extends Error {}

function isSpace(code) {
  return code === 32 || (code >= 9 && code <= 13 && code !== 11);
}

function strip(text) {
  return Array.from(text).filter((ch) => !(ch.length === 1 && isSpace(ch.charCodeAt(0)))).join('');
}

function around(text, at) {
  const chars = Array.from(text);
  return chars.slice(Math.max(0, at - 12), at + 12).join('');
}

function mount(html, parent) {
  const url = `http://inkline.localhost/book/${BOOK}/raw/OEBPS/Text/ch.xhtml?spine=3&layout=scrolled&parent=${encodeURIComponent(parent)}`;
  return new Promise((resolve, reject) => {
    const dom = new JSDOM(html, {
      runScripts: 'dangerously',
      pretendToBeVisual: true,
      url,
      virtualConsole: new VirtualConsole(),
      beforeParse(window) {
        window.Range.prototype.getBoundingClientRect = function () {
          return { x: 0, y: 0, top: 0, left: 0, right: 0, bottom: 0, width: 0, height: 0 };
        };
        window.Text.prototype.splitText = function (offset) {
          const range = this.ownerDocument.createRange();
          range.setStart(this, offset);
          range.collapse(true);
          const marker = this.ownerDocument.createTextNode('');
          range.insertNode(marker);
          const tail = marker.nextSibling;
          marker.remove();
          return tail;
        };
      },
    });
    dom.window.addEventListener('load', () => resolve(dom.window));
    dom.window.addEventListener('error', (event) => reject(new Check(`script error: ${event.message}`)));
    setTimeout(() => reject(new Check('the chapter never finished loading')), 20000);
  });
}

const tick = () => new Promise((resolve) => setTimeout(resolve, 0));

async function checkText(window, bridge, expected, name) {
  const text = bridge.text();
  if (text === expected) return;
  const got = Array.from(text);
  const want = Array.from(expected);
  let at = 0;
  while (at < got.length && at < want.length && got[at] === want[at]) at += 1;
  throw new Check(
    `${name}: the text differs at character ${at} (bridge ${got.length}, core ${want.length}): ` +
      `bridge ${JSON.stringify(around(text, at))} vs core ${JSON.stringify(around(expected, at))}`
  );
}

function checkAddresses(window, bridge, expected, name) {
  const doc = window.document;
  const count = Array.from(expected).length;
  if (count === 0) {
    if (doc.querySelectorAll('mark.inkline-hl').length !== 0) throw new Check(`${name}: an empty chapter has marks`);
    return;
  }
  // Every character, found from its offset, is the character the offset says it is.
  for (let index = 0; index <= count; index++) {
    const point = bridge.pointBefore(index);
    if (!point || !point.node || point.node.nodeType !== 3) {
      throw new Check(`${name}: pointBefore(${index}) is not in a text node`);
    }
    if (point.offset < 0 || point.offset > point.node.data.length) {
      throw new Check(`${name}: pointBefore(${index}) is outside its text node`);
    }
    const back = bridge.offsetOfPoint(point.node, point.offset);
    if (back !== index) throw new Check(`${name}: the point of character ${index} maps back to ${back}`);
  }
  // Offsets never go back along the document, wherever a point is taken — inside text that is
  // not read, too: a point there has the address of where it sits, never one of its own.
  const walker = doc.createTreeWalker(doc.body, 4 /* NodeFilter.SHOW_TEXT */);
  let last = 0;
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    // Every position of a short node, a sample of a long one, its end always included.
    const step = Math.max(1, Math.ceil(node.data.length / 400));
    for (let at = 0; ; at += step) {
      const probed = Math.min(at, node.data.length);
      const offset = bridge.offsetOfPoint(node, probed);
      if (offset < last || offset > count) {
        throw new Check(`${name}: offset ${offset} at <${node.parentNode.nodeName}> +${probed} is out of order`);
      }
      last = offset;
      if (probed === node.data.length) break;
    }
  }
}

// A selection reported the way the bridge reports it, for a range of the text.
async function selectionOf(window, bridge, start, end) {
  const from = bridge.pointBefore(start);
  const to = bridge.pointBefore(end);
  window.getSelection().setBaseAndExtent(from.node, from.offset, to.node, to.offset);
  window.document.dispatchEvent(new window.Event('pointerup'));
  await tick();
  const sent = bridge.sent;
  const message = sent[sent.length - 1];
  if (!message || message.type !== 'bridge:selection') {
    throw new Check(`no selection was reported for [${start}, ${end}); last message ${JSON.stringify(message)}`);
  }
  return message;
}

async function checkSelection(window, bridge, expected, name) {
  const chars = Array.from(expected);
  if (chars.length < 8) return;
  const picks = new Set([0, 1, Math.floor(chars.length / 3), Math.floor(chars.length / 2), chars.length - 6]);
  for (const start of picks) {
    const end = Math.min(chars.length, start + 5);
    // What is reported is the range with whitespace trimmed off both ends.
    let first = start;
    let last = end;
    while (first < last && chars[first].length === 1 && isSpace(chars[first].charCodeAt(0))) first += 1;
    while (last > first && chars[last - 1].length === 1 && isSpace(chars[last - 1].charCodeAt(0))) last -= 1;
    if (first === last) continue;
    const message = await selectionOf(window, bridge, start, end);
    const wanted = {
      channel: CHANNEL,
      type: 'bridge:selection',
      bookId: BOOK,
      spineIndex: 3,
      startChar: first,
      endChar: last,
      quoteExact: chars.slice(first, last).join(''),
      quotePrefix: chars.slice(Math.max(0, first - 32), first).join(''),
      quoteSuffix: chars.slice(last, last + 32).join(''),
    };
    for (const key of Object.keys(wanted)) {
      if (message[key] !== wanted[key]) {
        throw new Check(`${name}: selection from ${start}: ${key} is ${JSON.stringify(message[key])}, not ${JSON.stringify(wanted[key])}`);
      }
    }
    // The frame the host positions its bar by.
    if (!message.rect || typeof message.rect.left !== 'number') throw new Check(`${name}: the selection has no rect`);
  }
  // A selection that goes away is announced too.
  window.getSelection().removeAllRanges();
  window.document.dispatchEvent(new window.Event('pointerup'));
  await tick();
  const last = bridge.sent[bridge.sent.length - 1];
  if (last.type !== 'bridge:selection-cleared') throw new Check(`${name}: a cleared selection was not announced`);
}

function readableNodes(window) {
  // Text nodes of the chapter that carry text a reader sees.
  const doc = window.document;
  const walker = doc.createTreeWalker(doc.body, 4 /* NodeFilter.SHOW_TEXT */);
  let count = 0;
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    if (node.parentElement.closest('script, style, title, desc, defs')) continue;
    if (Array.from(node.data).some((ch) => ch.length !== 1 || !isSpace(ch.charCodeAt(0)))) count += 1;
  }
  return count;
}

function annotationOver(chars, start, end, id, color) {
  return {
    id,
    start_char: start,
    end_char: end,
    quote_exact: chars.slice(start, end).join(''),
    quote_prefix: chars.slice(Math.max(0, start - 32), start).join(''),
    quote_suffix: chars.slice(end, end + 32).join(''),
    color,
    note: '',
  };
}

function checkMarks(window, bridge, expected, annotation, name) {
  const doc = window.document;
  const marks = Array.from(doc.querySelectorAll('mark.inkline-hl'));
  if (marks.length === 0) {
    throw new Check(`${name}: nothing was highlighted for ${JSON.stringify(annotation.quote_exact)}`);
  }
  const className = `inkline-hl inkline-hl-${annotation.color}`;
  for (const mark of marks) {
    if (mark.className !== className) throw new Check(`${name}: mark class is ${mark.className}`);
    if (mark.getAttribute('data-annotation-id') !== annotation.id) {
      throw new Check(`${name}: a mark lost its annotation id`);
    }
    if (!mark.textContent) throw new Check(`${name}: an empty mark`);
  }
  // The marks hold the quote and nothing else; line breaks live between the nodes.
  const marked = marks.map((mark) => mark.textContent).join('');
  if (strip(marked) !== strip(annotation.quote_exact)) {
    throw new Check(
      `${name}: the marks hold ${JSON.stringify(marked)}, the quote is ${JSON.stringify(annotation.quote_exact)}`
    );
  }
  // Stylesheets, titles and the non-rendered parts of an SVG are left exactly as they were.
  for (const untouched of doc.querySelectorAll('style, title, desc, defs, script')) {
    if (untouched.querySelector('mark')) throw new Check(`${name}: a mark was put inside <${untouched.localName}>`);
  }
  // Not one character moved: the text and its addresses are what they were.
  if (bridge.text() !== expected) throw new Check(`${name}: highlighting changed the text`);
  const first = bridge.pointBefore(0);
  if (bridge.offsetOfPoint(first.node, first.offset) !== 0) {
    throw new Check(`${name}: addresses broke after highlighting`);
  }
  return marks.length;
}

function checkAnnotations(window, bridge, expected, name) {
  const chars = Array.from(expected);
  const breaks = [];
  for (let at = 0; at < chars.length; at += 1) if (chars[at] === '\n') breaks.push(at);
  // Quotes across the first line breaks, across the start of every further text node (inline
  // boundaries break nothing), and one at the end of the chapter, which may sit inside a
  // single node.
  const candidates = breaks.slice(0, 6).map((at) => [Math.max(0, at - 2), Math.min(chars.length, at + 3)]);
  const walker = window.document.createTreeWalker(window.document.body, 4 /* NodeFilter.SHOW_TEXT */);
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    if (node.parentElement.closest('script, style, title, desc, defs')) continue;
    const at = bridge.offsetOfPoint(node, 0);
    if (at > 0 && at < chars.length) candidates.push([Math.max(0, at - 2), Math.min(chars.length, at + 3)]);
  }
  if (chars.length >= 2) candidates.push([Math.max(0, chars.length - 5), chars.length]);
  let widest = 0;
  candidates.forEach(([start, end], index) => {
    if (end - start < 2) return;
    const annotation = annotationOver(chars, start, end, `9f1c0d6e-${index}-4000-8000-000000000001`, 'rose');
    bridge.renderAnnotations([annotation]);
    widest = Math.max(widest, checkMarks(window, bridge, expected, annotation, name));

    // The saved offsets are used when they still hold; otherwise the quote is looked for.
    const found = bridge.locate(annotation);
    if (!found || found.start !== start || found.end !== end) {
      throw new Check(`${name}: an annotation in place was located at ${JSON.stringify(found)}`);
    }
    const healed = bridge.locate({ ...annotation, start_char: start + 5, end_char: end + 5 });
    if (!healed || healed.start !== start || healed.end !== end) {
      throw new Check(
        `${name}: a moved annotation was re-anchored to ${JSON.stringify(healed)}, not ${start}`
      );
    }
    if (bridge.locate({ ...annotation, quote_exact: '℘ no such quote ℘' }) !== null) {
      throw new Check(`${name}: a quote that is not in the chapter was located`);
    }
    if (bridge.locate({ ...annotation, quote_exact: 42 }) !== null) {
      throw new Check(`${name}: something that is not a quote was located`);
    }

    bridge.clearMarks();
    if (bridge.markCount() !== 0 || bridge.text() !== expected) {
      throw new Check(`${name}: clearing the marks left something behind`);
    }
  });
  if (candidates.length === 0) return;
  // A chapter of several text nodes has a quote that spans more than one of them: one mark
  // per node, all under one annotation.
  if (readableNodes(window) >= 2 && widest < 2) {
    throw new Check(`${name}: no quote was ever drawn across text nodes`);
  }

  // Two annotations that overlap: each keeps its own marks, and the text is still the text.
  if (chars.length >= 9) {
    const first = annotationOver(chars, 0, 6, 'aaaaaaaa-0000-4000-8000-000000000001', 'blue');
    const second = annotationOver(chars, 3, 9, 'bbbbbbbb-0000-4000-8000-000000000002', 'green');
    bridge.renderAnnotations([first, second]);
    const doc = window.document;
    const ofFirst = doc.querySelectorAll('mark[data-annotation-id="aaaaaaaa-0000-4000-8000-000000000001"]');
    const ofSecond = doc.querySelectorAll('mark[data-annotation-id="bbbbbbbb-0000-4000-8000-000000000002"]');
    if (ofFirst.length === 0 || ofSecond.length === 0) {
      throw new Check(`${name}: an overlapping annotation was lost (${ofFirst.length} and ${ofSecond.length} marks)`);
    }
    if (strip(Array.from(ofFirst).map((mark) => mark.textContent).join('')) !== strip(first.quote_exact)) {
      throw new Check(`${name}: the first of two overlapping annotations lost text`);
    }
    if (strip(Array.from(ofSecond).map((mark) => mark.textContent).join('')) !== strip(second.quote_exact)) {
      throw new Check(`${name}: the second of two overlapping annotations lost text`);
    }
    if (bridge.text() !== expected) throw new Check(`${name}: overlapping highlights changed the text`);
    bridge.clearMarks();
    if (bridge.markCount() !== 0) throw new Check(`${name}: overlapping marks were not cleared`);
  }
}

function post(window, data, origin, source) {
  // jsdom keeps neither `source` nor `origin` from the event's initializer: they are put on
  // the event itself.
  const event = new window.MessageEvent('message', { data });
  Object.defineProperty(event, 'origin', { value: origin || HOST });
  Object.defineProperty(event, 'source', { value: source === undefined ? window : source });
  window.dispatchEvent(event);
}

async function checkHostMessages(window, bridge, name) {
  const chars = Array.from(bridge.text());
  // Only the parent window, only from the origin it named in the URL, only on the channel.
  if (chars.length > 0) {
    const render = {
      channel: CHANNEL,
      type: 'host:render-annotations',
      annotations: [annotationOver(chars, 0, 1, 'cccccccc-0000-4000-8000-000000000003', 'slate')],
    };
    post(window, render, HOST, {});
    if (bridge.markCount() !== 0) throw new Check(`${name}: a message from another window was obeyed`);
    post(window, render, 'http://evil.localhost');
    if (bridge.markCount() !== 0) throw new Check(`${name}: a message from another origin was obeyed`);
    post(window, { ...render, channel: 'other' });
    if (bridge.markCount() !== 0) throw new Check(`${name}: a message on another channel was obeyed`);
    post(window, render);
    if (bridge.markCount() !== 1) throw new Check(`${name}: the host's annotations were not drawn`);
  }
  post(window, { channel: CHANNEL, type: 'host:turn-page', direction: 'next' });
  post(window, { channel: CHANNEL, type: 'host:turn-page', direction: 'sideways' });
  post(window, { channel: CHANNEL, type: 'host:jump-to', charOffset: 0 });
  post(window, { channel: CHANNEL, type: 'host:apply-settings', settings: null });
  post(window, {
    channel: CHANNEL,
    type: 'host:apply-settings',
    settings: { theme: 'sepia', font_family: 'mono', font_size_px: 21, line_height: 1.5, max_width_ch: 40, layout_mode: 'paginated' },
  });
  const html = window.document.documentElement;
  const body = window.document.body;
  const style = html.getAttribute('style') || '';
  if (style !== html.style.cssText || !style.includes('--inkline-bg: #F6F1E5')) {
    throw new Check(`${name}: the sepia palette was not applied: ${style}`);
  }
  if (!html.classList.contains('inkline-paged')) throw new Check(`${name}: paginated layout was not applied`);
  const bodyStyle = body.getAttribute('style') || '';
  for (const wanted of ['font-size: 21px', 'line-height: 1.5', 'column-width:']) {
    if (!bodyStyle.includes(wanted)) throw new Check(`${name}: "${wanted}" was not applied: ${bodyStyle}`);
  }
  if (body.style.getPropertyValue('background-color') !== 'rgb(246, 241, 229)' && body.style.getPropertyValue('background-color') !== '#F6F1E5') {
    throw new Check(`${name}: body background-color was not updated for sepia: ${body.style.getPropertyValue('background-color')}`);
  }
  // Dual-anchor context tie-breaking inside the ±200 window.
  if (chars.length >= 6) {
    const q = chars.slice(0, 1);
    const dup = q.join('') === chars.slice(chars.length - 1, chars.length).join('');
    if (dup) {
      const second = chars.length - 1;
      const picked = bridge.locate({
        start_char: 100,
        end_char: 101,
        quote_exact: q.join(''),
        quote_prefix: chars.slice(Math.max(0, second - 4), second).join(''),
        quote_suffix: '',
      });
      if (picked && picked.start === 0 && Math.abs(second - 100) <= 200) {
        throw new Check(`${name}: context did not break the tie between 0 and ${second}`);
      }
    }
  }
  // Out-of-range values change nothing.
  post(window, {
    channel: CHANNEL,
    type: 'host:apply-settings',
    settings: { font_size_px: 400, line_height: -1, max_width_ch: 1, theme: 'neon', font_family: 'comic', layout_mode: 'scrolled' },
  });
  if (!(body.getAttribute('style') || '').includes('font-size: 21px')) {
    throw new Check(`${name}: an impossible font size was applied: ${body.getAttribute('style')}`);
  }
  if (html.classList.contains('inkline-paged')) throw new Check(`${name}: scrolled layout was not applied`);
  // M4-01 regression: repeated host:apply-settings and resize must never emit bridge:ready again.
  const readyBefore = bridge.sent.filter((message) => message.type === 'bridge:ready').length;
  if (readyBefore !== 1) {
    throw new Check(`${name}: bridge:ready fired ${readyBefore} times after host:apply-settings (expected 1)`);
  }
  const progressBefore = bridge.sent.filter((message) => message.type === 'bridge:progress').length;
  window.dispatchEvent(new window.Event('resize'));
  await new Promise((resolve) => setTimeout(resolve, 40));
  if (bridge.sent.filter((message) => message.type === 'bridge:ready').length !== 1) {
    throw new Check(`${name}: resize re-emitted bridge:ready`);
  }
  if (bridge.sent.filter((message) => message.type === 'bridge:progress').length <= progressBefore) {
    throw new Check(`${name}: resize did not emit bridge:progress`);
  }
  // M4-06 regression: global shortcuts pressed while the chapter frame has focus are forwarded.
  for (const init of [
    { key: 'f', ctrlKey: true },
    { key: 'F11' },
    { key: 'Tab', ctrlKey: true, shiftKey: true },
    { key: 'b', ctrlKey: true },
    { key: '=', ctrlKey: true },
    { key: '-', ctrlKey: true },
  ]) {
    const ev = new window.KeyboardEvent('keydown', { ...init, cancelable: true });
    window.document.dispatchEvent(ev);
    if (!ev.defaultPrevented) throw new Check(`${name}: shortcut ${JSON.stringify(init)} did not preventDefault`);
    const lastMsg = bridge.sent[bridge.sent.length - 1];
    if (
      !lastMsg ||
      lastMsg.type !== 'bridge:shortcut' ||
      lastMsg.key !== init.key ||
      lastMsg.ctrl !== Boolean(init.ctrlKey) ||
      lastMsg.shift !== Boolean(init.shiftKey)
    ) {
      throw new Check(`${name}: shortcut ${JSON.stringify(init)} sent ${JSON.stringify(lastMsg)}`);
    }
  }
  // M4-08 regression: host:clear-selection clears any active text selection inside the iframe.
  if (chars.length >= 2) {
    const from = bridge.pointBefore(0);
    const to = bridge.pointBefore(2);
    window.getSelection().setBaseAndExtent(from.node, from.offset, to.node, to.offset);
    post(window, { channel: CHANNEL, type: 'host:clear-selection' });
    if (!window.getSelection().isCollapsed) {
      throw new Check(`${name}: host:clear-selection did not clear the iframe selection`);
    }
  }
  bridge.clearMarks();
}

function checkV2Features(window, bridge, expected, name) {
  const doc = window.document;
  const chars = Array.from(expected);
  if (chars.length < 6) return;

  // V2-01: transient search highlight across nodes, Unicode scalar length, text invariant,
  // no annotation-click on click, and automatic cleanup before renderAnnotations / on click.
  const hitNeedle = 'inline text';
  const hitPos = expected.indexOf(hitNeedle);
  const useStart = hitPos >= 0 ? Array.from(expected.slice(0, hitPos)).length : 2;
  const useLen = hitPos >= 0 ? Array.from(hitNeedle).length : 3;
  const beforeLen = bridge.sent.length;
  post(window, {
    channel: CHANNEL,
    type: 'host:jump-to',
    charOffset: useStart,
    highlightLength: useLen,
  });
  if (bridge.transientCount() < 1) {
    throw new Check(`${name}: host:jump-to with highlightLength created no transient span`);
  }
  const hitSpans = Array.from(doc.querySelectorAll('span.inkline-search-hit[data-inkline-transient="1"]'));
  if (hitSpans.length === 0) throw new Check(`${name}: missing .inkline-search-hit transient span`);
  if (hitSpans.some((el) => el.matches('mark.inkline-hl'))) {
    throw new Check(`${name}: transient highlight used mark.inkline-hl`);
  }
  if (hitPos >= 0) {
    const joined = hitSpans.map((el) => el.textContent).join('');
    if (joined !== hitNeedle) {
      throw new Check(`${name}: transient spans wrapped ${JSON.stringify(joined)}, expected ${JSON.stringify(hitNeedle)}`);
    }
  }
  if (bridge.text() !== expected) {
    throw new Check(`${name}: transient highlight altered bridge.text()`);
  }
  // Clicking a transient highlight must NOT trigger bridge:annotation-click, and clears it.
  const beforeClick = bridge.sent.length;
  hitSpans[0].dispatchEvent(new window.MouseEvent('click', { bubbles: true, cancelable: true }));
  const clickMsgs = bridge.sent.slice(beforeClick).filter((m) => m.type === 'bridge:annotation-click');
  if (clickMsgs.length !== 0) {
    throw new Check(`${name}: clicking transient highlight emitted bridge:annotation-click`);
  }
  if (bridge.transientCount() !== 0) {
    throw new Check(`${name}: clicking document did not clear transient highlight`);
  }
  if (bridge.text() !== expected) {
    throw new Check(`${name}: clearing transient highlight via click altered bridge.text()`);
  }

  // renderAnnotations must also clear any active transient span without leaving debris.
  post(window, { channel: CHANNEL, type: 'host:jump-to', charOffset: useStart, highlightLength: useLen });
  if (bridge.transientCount() < 1) throw new Check(`${name}: second jump-to did not highlight`);
  post(window, { channel: CHANNEL, type: 'host:render-annotations', annotations: [] });
  if (bridge.transientCount() !== 0) {
    throw new Check(`${name}: renderAnnotations did not clear transient spans`);
  }
  if (bridge.text() !== expected) {
    throw new Check(`${name}: renderAnnotations after transient highlight altered bridge.text()`);
  }

  // Out-of-range highlightLength (0, -1, 257) must be ignored without creating spans.
  for (const badLen of [0, -1, 257]) {
    post(window, { channel: CHANNEL, type: 'host:jump-to', charOffset: useStart, highlightLength: badLen });
    if (bridge.transientCount() !== 0) {
      throw new Check(`${name}: invalid highlightLength ${badLen} created transient spans`);
    }
  }

  // V2-03: Alt+ArrowLeft and Alt+ArrowRight forward bridge:shortcut with alt: true.
  for (const key of ['ArrowLeft', 'ArrowRight']) {
    const ev = new window.KeyboardEvent('keydown', { key, altKey: true, cancelable: true });
    doc.dispatchEvent(ev);
    if (!ev.defaultPrevented) throw new Check(`${name}: Alt+${key} did not preventDefault`);
    const lastMsg = bridge.sent[bridge.sent.length - 1];
    if (!lastMsg || lastMsg.type !== 'bridge:shortcut' || lastMsg.key !== key || lastMsg.alt !== true) {
      throw new Check(`${name}: Alt+${key} sent ${JSON.stringify(lastMsg)}`);
    }
  }

  // Chapter-specific V2-02 (image click vs linked image) & V2-03 (footnote preview vs plain anchor).
  const standaloneImg = doc.getElementById('standalone-img');
  const linkedImg = doc.getElementById('linked-img');
  const ref1 = doc.getElementById('ref1');
  const ref2 = doc.getElementById('ref2');
  const secLink = doc.getElementById('sec-link');
  if (standaloneImg && linkedImg && ref1 && ref2 && secLink) {
    const beforeImg = bridge.sent.length;
    standaloneImg.dispatchEvent(new window.MouseEvent('click', { bubbles: true, cancelable: true }));
    const imgMsgs = bridge.sent.slice(beforeImg);
    if (imgMsgs.length !== 1 || imgMsgs[0].type !== 'bridge:image-click') {
      throw new Check(`${name}: standalone img click sent ${JSON.stringify(imgMsgs)}`);
    }
    if (!imgMsgs[0].src.includes('OEBPS/Images/fig.png') || imgMsgs[0].alt !== 'Figure 1') {
      throw new Check(`${name}: bridge:image-click payload wrong: ${JSON.stringify(imgMsgs[0])}`);
    }

    // Linked <img> must still trigger bridge:navigate-internal, NOT bridge:image-click.
    const beforeLinkedImg = bridge.sent.length;
    linkedImg.dispatchEvent(new window.MouseEvent('click', { bubbles: true, cancelable: true }));
    const linkedMsgs = bridge.sent.slice(beforeLinkedImg);
    if (linkedMsgs.length !== 1 || linkedMsgs[0].type !== 'bridge:navigate-internal') {
      throw new Check(`${name}: linked img click sent ${JSON.stringify(linkedMsgs)}`);
    }

    // Footnote click emits bridge:footnote-preview with collapsed plain text.
    const beforeFn1 = bridge.sent.length;
    ref1.dispatchEvent(new window.MouseEvent('click', { bubbles: true, cancelable: true }));
    const fn1Msgs = bridge.sent.slice(beforeFn1);
    if (fn1Msgs.length !== 1 || fn1Msgs[0].type !== 'bridge:footnote-preview') {
      throw new Check(`${name}: fn1 click sent ${JSON.stringify(fn1Msgs)}`);
    }
    if (fn1Msgs[0].text !== 'First footnote with extra spaces.') {
      throw new Check(`${name}: fn1 text wrong: ${JSON.stringify(fn1Msgs[0].text)}`);
    }

    // Long footnote (> 1200 Unicode scalars) is truncated to 1200 + '…'.
    const beforeFn2 = bridge.sent.length;
    ref2.dispatchEvent(new window.MouseEvent('click', { bubbles: true, cancelable: true }));
    const fn2Msgs = bridge.sent.slice(beforeFn2);
    if (fn2Msgs.length !== 1 || fn2Msgs[0].type !== 'bridge:footnote-preview') {
      throw new Check(`${name}: fn2 click sent ${JSON.stringify(fn2Msgs)}`);
    }
    const fn2Chars = Array.from(fn2Msgs[0].text);
    if (fn2Chars.length !== 1201 || !fn2Msgs[0].text.endsWith('…')) {
      throw new Check(`${name}: fn2 truncation wrong (len=${fn2Chars.length})`);
    }

    // Ordinary same-chapter anchor still emits bridge:navigate-internal (not footnote-preview).
    const beforeSec = bridge.sent.length;
    secLink.dispatchEvent(new window.MouseEvent('click', { bubbles: true, cancelable: true }));
    const secMsgs = bridge.sent.slice(beforeSec);
    if (secMsgs.length !== 1 || secMsgs[0].type !== 'bridge:navigate-internal') {
      throw new Check(`${name}: ordinary anchor sent ${JSON.stringify(secMsgs)}`);
    }

    // V2-R3: Standard EPUB 3 epub:type="noteref" -> epub:type="footnote" (non-fn* id, no role)
    // survives sanitize_xhtml and triggers bridge:footnote-preview.
    const ref3 = doc.getElementById('ref3');
    const explain1 = doc.getElementById('explain1');
    if (ref3 && explain1) {
      if (ref3.getAttribute('epub:type') !== 'noteref') {
        throw new Check(`${name}: sanitize_xhtml stripped epub:type="noteref" from #ref3`);
      }
      if (explain1.getAttribute('epub:type') !== 'footnote') {
        throw new Check(`${name}: sanitize_xhtml stripped epub:type="footnote" from #explain1`);
      }
      const beforeFn3 = bridge.sent.length;
      ref3.dispatchEvent(new window.MouseEvent('click', { bubbles: true, cancelable: true }));
      const fn3Msgs = bridge.sent.slice(beforeFn3);
      if (fn3Msgs.length !== 1 || fn3Msgs[0].type !== 'bridge:footnote-preview') {
        throw new Check(`${name}: epub:type noteref click sent ${JSON.stringify(fn3Msgs)}`);
      }
      if (fn3Msgs[0].text !== 'EPUB 3 semantic footnote.') {
        throw new Check(`${name}: epub:type footnote text wrong: ${JSON.stringify(fn3Msgs[0].text)}`);
      }
    }
  }

  // V2-R2: clicking blank document area and pressing Escape both emit bridge:dismiss.
  const beforeBlank = bridge.sent.length;
  doc.body.dispatchEvent(new window.MouseEvent('click', { bubbles: true, cancelable: true }));
  const blankMsgs = bridge.sent.slice(beforeBlank).filter((m) => m.type === 'bridge:dismiss');
  if (blankMsgs.length !== 1) {
    throw new Check(`${name}: clicking blank area did not emit bridge:dismiss: ${JSON.stringify(bridge.sent.slice(beforeBlank))}`);
  }
  const beforeEsc = bridge.sent.length;
  doc.dispatchEvent(new window.KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }));
  const escMsgs = bridge.sent.slice(beforeEsc).filter((m) => m.type === 'bridge:dismiss');
  if (escMsgs.length !== 1) {
    throw new Check(`${name}: pressing Escape did not emit bridge:dismiss: ${JSON.stringify(bridge.sent.slice(beforeEsc))}`);
  }

  void beforeLen;
}

function checkMessages(bridge, name) {
  const ready = bridge.sent.filter((message) => message.type === 'bridge:ready');
  const progress = bridge.sent.filter((message) => message.type === 'bridge:progress');
  if (ready.length !== 1 || progress.length === 0) {
    throw new Check(`${name}: expected exactly 1 bridge:ready and >=1 progress (got ready=${ready.length}, progress=${progress.length})`);
  }
  for (const message of bridge.sent) {
    if (message.channel !== CHANNEL || message.bookId !== BOOK || message.spineIndex !== 3) {
      throw new Check(`${name}: a message is not stamped with where it came from: ${JSON.stringify(message)}`);
    }
  }
  const last = ready[0];
  if (last.layoutMode !== 'scrolled' || last.charCount !== Array.from(bridge.text()).length) {
    throw new Check(`${name}: the layout message is not about this chapter: ${JSON.stringify(last)}`);
  }
}

async function checkChapter(dir, name) {
  const html = readFileSync(join(dir, name), 'utf8');
  const expected = readFileSync(join(dir, name.replace(/\.html$/, '.txt')), 'utf8');
  const window = await mount(html, HOST);
  const bridge = window.__inklineBridge;
  if (!bridge) throw new Check('the bridge did not run');
  await checkText(window, bridge, expected, name);
  checkAddresses(window, bridge, expected, name);
  await checkSelection(window, bridge, expected, name);
  await checkAnnotations(window, bridge, expected, name);
  await checkHostMessages(window, bridge, name);
  checkV2Features(window, bridge, expected, name);
  checkMessages(bridge, name);
  window.close();
}

async function main() {
  const dir = process.argv[2];
  if (!dir) {
    console.error('usage: node bridge-check.mjs <directory of N.html / N.txt pairs>');
    process.exit(2);
  }
  const names = readdirSync(dir)
    .filter((file) => /^\d+\.html$/.test(file))
    .sort((a, b) => Number(a) - Number(b));
  if (names.length === 0) throw new Check(`no chapters in ${dir}`);
  const failures = [];
  for (const name of names) {
    try {
      await checkChapter(dir, name);
    } catch (error) {
      failures.push(error instanceof Check ? error.message : `${error.stack}`);
    }
  }
  if (failures.length > 0) {
    console.error(`bridge check failed for ${failures.length} of ${names.length} chapters:`);
    for (const failure of failures) console.error(`  - ${failure}`);
    process.exit(1);
  }
  console.log(`bridge check passed for ${names.length} chapters`);
}

main().catch((error) => {
  console.error(error instanceof Check ? error.message : error.stack);
  process.exit(1);
});
