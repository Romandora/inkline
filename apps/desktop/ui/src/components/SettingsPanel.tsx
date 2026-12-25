import type { FontPreset, LayoutMode, ReaderSettings, ThemeMode } from '../types';

interface SettingsPanelProps {
  settings: ReaderSettings;
  onChange: (patch: Partial<ReaderSettings>) => void;
  onClose: () => void;
}

const THEMES: { value: ThemeMode; label: string }[] = [
  { value: 'dark', label: '暗黑' },
  { value: 'sepia', label: '纸感' },
  { value: 'light', label: '冷白' },
];

const FONTS: { value: FontPreset; label: string }[] = [
  { value: 'serif', label: '衬线' },
  { value: 'sans', label: '无衬线' },
  { value: 'mono', label: '等宽' },
];

const LAYOUTS: { value: LayoutMode; label: string }[] = [
  { value: 'scrolled', label: '滚动' },
  { value: 'paginated', label: '分页' },
];

export function SettingsPanel({ settings, onChange, onClose }: SettingsPanelProps) {
  return (
    <aside className="settings-panel" aria-label="排版设置">
      <div className="settings-header">
        <span>排版与主题</span>
        <button type="button" className="inline-btn" onClick={onClose}>
          关闭
        </button>
      </div>

      <div className="settings-group">
        <span className="settings-label">主题</span>
        <div className="segmented">
          {THEMES.map((item) => (
            <button
              key={item.value}
              type="button"
              className={settings.theme === item.value ? 'active' : ''}
              onClick={() => onChange({ theme: item.value })}
            >
              {item.label}
            </button>
          ))}
        </div>
      </div>

      <div className="settings-group">
        <span className="settings-label">阅读模式</span>
        <div className="segmented">
          {LAYOUTS.map((item) => (
            <button
              key={item.value}
              type="button"
              className={settings.layout_mode === item.value ? 'active' : ''}
              onClick={() => onChange({ layout_mode: item.value })}
            >
              {item.label}
            </button>
          ))}
        </div>
      </div>

      <div className="settings-group">
        <span className="settings-label">字体</span>
        <div className="segmented">
          {FONTS.map((item) => (
            <button
              key={item.value}
              type="button"
              className={settings.font_family === item.value ? 'active' : ''}
              onClick={() => onChange({ font_family: item.value })}
            >
              {item.label}
            </button>
          ))}
        </div>
      </div>

      <div className="settings-group">
        <label className="settings-label" htmlFor="inkline-font-size">
          <span>字号</span>
          <span className="settings-value">{settings.font_size_px} px</span>
        </label>
        <input
          id="inkline-font-size"
          className="range-input"
          type="range"
          min={12}
          max={36}
          step={1}
          value={settings.font_size_px}
          onChange={(event) => onChange({ font_size_px: Number(event.target.value) })}
        />
      </div>

      <div className="settings-group">
        <label className="settings-label" htmlFor="inkline-line-height">
          <span>行高</span>
          <span className="settings-value">{settings.line_height.toFixed(2)}</span>
        </label>
        <input
          id="inkline-line-height"
          className="range-input"
          type="range"
          min={1.2}
          max={2.4}
          step={0.05}
          value={settings.line_height}
          onChange={(event) => onChange({ line_height: Number(event.target.value) })}
        />
      </div>

      <div className="settings-group">
        <label className="settings-label" htmlFor="inkline-max-width">
          <span>版心宽度</span>
          <span className="settings-value">{settings.max_width_ch} ch</span>
        </label>
        <input
          id="inkline-max-width"
          className="range-input"
          type="range"
          min={44}
          max={110}
          step={2}
          value={settings.max_width_ch}
          onChange={(event) => onChange({ max_width_ch: Number(event.target.value) })}
        />
      </div>
    </aside>
  );
}
