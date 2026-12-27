import { getCurrentWindow } from "@tauri-apps/api/window";
import appIcon from "../assets/app-icon.png";

export default function TitleBar() {
  const win = getCurrentWindow();

  const handleMinimize = () => {
    void win.minimize();
  };

  const handleToggleMaximize = () => {
    void win.toggleMaximize();
  };

  const handleClose = () => {
    void win.close();
  };

  return (
    <header className="titlebar" data-tauri-drag-region>
      <div className="titlebar-brand" data-tauri-drag-region>
        <img
          src={appIcon}
          alt=""
          className="titlebar-icon"
          width={20}
          height={20}
          draggable={false}
          data-tauri-drag-region
        />
        <span className="titlebar-title" data-tauri-drag-region>
          Academic Paper Checker
        </span>
      </div>

      <div className="titlebar-spacer" data-tauri-drag-region />

      <div className="titlebar-controls">
        <button
          type="button"
          className="titlebar-btn"
          onClick={handleMinimize}
          aria-label="最小化"
          title="最小化"
        >
          <svg width="11" height="11" viewBox="0 0 12 12" fill="none" stroke="currentColor" strokeWidth="1.2" aria-hidden="true">
            <line x1="1" y1="6" x2="11" y2="6" />
          </svg>
        </button>
        <button
          type="button"
          className="titlebar-btn"
          onClick={handleToggleMaximize}
          aria-label="最大化 / 元に戻す"
          title="最大化 / 元に戻す"
        >
          <svg width="11" height="11" viewBox="0 0 12 12" fill="none" stroke="currentColor" strokeWidth="1.2" aria-hidden="true">
            <rect x="1.5" y="1.5" width="9" height="9" />
          </svg>
        </button>
        <button
          type="button"
          className="titlebar-btn titlebar-btn-close"
          onClick={handleClose}
          aria-label="閉じる"
          title="閉じる"
        >
          <svg width="11" height="11" viewBox="0 0 12 12" fill="none" stroke="currentColor" strokeWidth="1.2" aria-hidden="true">
            <line x1="2" y1="2" x2="10" y2="10" />
            <line x1="10" y1="2" x2="2" y2="10" />
          </svg>
        </button>
      </div>
    </header>
  );
}
