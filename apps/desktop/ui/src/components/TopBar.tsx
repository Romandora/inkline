import type { Tab } from '../App';

interface TopBarProps {
  tabs: Tab[];
  activeId: string | null;
  showingLibrary: boolean;
  sidebarOpen: boolean;
  onLibrary: () => void;
  onActivate: (bookId: string) => void;
  onClose: (bookId: string) => void;
  onAdd: () => void;
  onSettings: () => void;
  onSearch: () => void;
  onToggleSidebar: () => void;
}

export function TopBar({
  tabs,
  activeId,
  showingLibrary,
  sidebarOpen,
  onLibrary,
  onActivate,
  onClose,
  onAdd,
  onSettings,
  onSearch,
  onToggleSidebar,
}: TopBarProps) {
  return (
    <header className="topbar" role="banner">
      <button
        type="button"
        className={`topbar-btn${showingLibrary ? ' active' : ''}`}
        onClick={onLibrary}
        title="书库"
      >
        书库
      </button>

      <div className="topbar-tabs" role="tablist" aria-label="打开的书籍">
        {tabs.map((tab) => {
          const isActive = !showingLibrary && tab.bookId === activeId;
          return (
            <div
              key={tab.bookId}
              role="tab"
              aria-selected={isActive}
              className={`tab${isActive ? ' active' : ''}`}
              onClick={() => onActivate(tab.bookId)}
              onAuxClick={(event) => {
                if (event.button === 1) {
                  event.preventDefault();
                  onClose(tab.bookId);
                }
              }}
              title={tab.book.summary.title}
            >
              <span className="tab-title">{tab.book.summary.title}</span>
              <button
                type="button"
                className="tab-close"
                aria-label={`关闭 ${tab.book.summary.title}`}
                onClick={(event) => {
                  event.stopPropagation();
                  onClose(tab.bookId);
                }}
              >
                ×
              </button>
            </div>
          );
        })}
        <button type="button" className="topbar-btn" onClick={onAdd} title="打开本地 EPUB (Ctrl+O)">
          +
        </button>
      </div>

      <div className="topbar-actions">
        <button type="button" className="topbar-btn" onClick={onSettings} title="排版与主题设置">
          Aa
        </button>
        <button
          type="button"
          className="topbar-btn"
          onClick={onSearch}
          disabled={!activeId}
          title="书内全文检索 (Ctrl+F)"
        >
          搜
        </button>
        <button
          type="button"
          className={`topbar-btn${sidebarOpen ? ' active' : ''}`}
          onClick={onToggleSidebar}
          disabled={!activeId || showingLibrary}
          title="切换左侧边栏 (Ctrl+B)"
        >
          侧栏
        </button>
      </div>
    </header>
  );
}
