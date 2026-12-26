import { chapterTitle, type Tab } from '../App';

interface StatusBarProps {
  showingReader: boolean;
  tab: Tab | null;
  immersive: boolean;
  onLibrary: () => void;
  onPrevChapter?: () => void;
  onNextChapter?: () => void;
  onNavBack?: () => void;
  onNavForward?: () => void;
}

export function StatusBar({
  showingReader,
  tab,
  onPrevChapter,
  onNextChapter,
  onNavBack,
  onNavForward,
}: StatusBarProps) {
  if (!showingReader || !tab) {
    return (
      <footer className="statusbar" role="contentinfo">
        <div className="status-left">
          <span>Inkline</span>
          <span className="status-sep">·</span>
          <span>本地书库</span>
        </div>
        <div className="status-right">
          <span>拖拽 .epub 或按 Ctrl+O 打开书籍</span>
        </div>
      </footer>
    );
  }

  const total = tab.book.spine.length;
  const title = chapterTitle(tab.book, tab.spineIndex);
  const percent = Math.max(0, Math.min(100, Math.round(tab.overallPercent)));
  const canPrev = tab.spineIndex > 0;
  const canNext = tab.spineIndex + 1 < total;

  return (
    <footer className="statusbar" role="contentinfo">
      <div className="status-left">
        <span>
          第 {tab.spineIndex + 1} / {total} 章
        </span>
        <span className="status-sep">·</span>
        <span className="status-title" title={title}>
          {title}
        </span>
      </div>
      <div className="status-right">
        <div className="status-nav">
          <button
            type="button"
            disabled={tab.historyBack.length === 0}
            onClick={onNavBack}
            title="后退 (Alt+←)"
          >
            ←
          </button>
          <button
            type="button"
            disabled={tab.historyForward.length === 0}
            onClick={onNavForward}
            title="前进 (Alt+→)"
          >
            →
          </button>
          <span className="status-sep">·</span>
          <button type="button" disabled={!canPrev} onClick={onPrevChapter} title="上一章">
            上一章
          </button>
          <button type="button" disabled={!canNext} onClick={onNextChapter} title="下一章">
            下一章
          </button>
        </div>
        <span className="status-sep">·</span>
        <span>{percent}%</span>
        {tab.pages > 1 && (
          <>
            <span className="status-sep">·</span>
            <span>
              {tab.page + 1} / {tab.pages} 页
            </span>
          </>
        )}
      </div>
    </footer>
  );
}
