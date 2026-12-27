import type { ReactNode } from "react";

interface MenuItem {
  key: string;
  label: string;
  icon: ReactNode;
}

const iconProps = {
  width: 16,
  height: 16,
  viewBox: "0 0 24 24",
  fill: "none",
  stroke: "currentColor",
  strokeWidth: 1.75,
  strokeLinecap: "round" as const,
  strokeLinejoin: "round" as const,
  "aria-hidden": true,
};

const MENU_ITEMS: MenuItem[] = [
  {
    key: "home",
    label: "ホーム",
    icon: (
      <svg {...iconProps}>
        <path d="M3 10.5 12 3l9 7.5" />
        <path d="M5 9.5V20a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1V9.5" />
        <path d="M9.5 21v-6h5v6" />
      </svg>
    ),
  },
  {
    key: "project",
    label: "プロジェクト",
    icon: (
      <svg {...iconProps}>
        <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z" />
      </svg>
    ),
  },
  {
    key: "settings",
    label: "API設定",
    icon: (
      <svg {...iconProps}>
        <line x1="4" y1="7" x2="20" y2="7" />
        <circle cx="9" cy="7" r="2" fill="var(--sidebar)" />
        <line x1="4" y1="12" x2="20" y2="12" />
        <circle cx="15" cy="12" r="2" fill="var(--sidebar)" />
        <line x1="4" y1="17" x2="20" y2="17" />
        <circle cx="10" cy="17" r="2" fill="var(--sidebar)" />
      </svg>
    ),
  },
  {
    key: "journal",
    label: "ジャーナル",
    icon: (
      <svg {...iconProps}>
        <path d="M2 5.5A2.5 2.5 0 0 1 4.5 3H12v17H4.5A2.5 2.5 0 0 0 2 22Z" />
        <path d="M22 5.5A2.5 2.5 0 0 0 19.5 3H12v17h7.5a2.5 2.5 0 0 1 2.5 2Z" />
      </svg>
    ),
  },
  {
    key: "preprocess",
    label: "前処理",
    icon: (
      <svg {...iconProps}>
        <path d="m12 3 9 4.5-9 4.5-9-4.5Z" />
        <path d="m3 12 9 4.5 9-4.5" />
        <path d="m3 16.5 9 4.5 9-4.5" />
      </svg>
    ),
  },
  {
    key: "sections",
    label: "本文分割",
    icon: (
      <svg {...iconProps}>
        <rect x="3" y="4" width="18" height="16" rx="2" />
        <line x1="9.5" y1="4" x2="9.5" y2="20" />
        <line x1="13" y1="9" x2="18" y2="9" />
        <line x1="13" y1="13" x2="18" y2="13" />
      </svg>
    ),
  },
  {
    key: "citations",
    label: "文献確認",
    icon: (
      <svg {...iconProps}>
        <path d="M4 19V5a1 1 0 0 1 1-1h2a1 1 0 0 1 1 1v14" />
        <path d="M10 19V7a1 1 0 0 1 1-1h2a1 1 0 0 1 1 1v12" />
        <path d="m16 19 3-13a1 1 0 0 1 1.2-.7l1.2.3a1 1 0 0 1 .7 1.2L19 19" />
        <line x1="3" y1="19" x2="21" y2="19" />
      </svg>
    ),
  },
  {
    key: "novelty",
    label: "新規性チェック",
    icon: (
      <svg {...iconProps}>
        <path d="M9 18h6" />
        <path d="M10 21h4" />
        <path d="M12 3a6 6 0 0 0-3.7 10.7c.7.6 1.2 1.4 1.2 2.3h5c0-.9.5-1.7 1.2-2.3A6 6 0 0 0 12 3Z" />
      </svg>
    ),
  },
  {
    key: "review",
    label: "原稿チェック",
    icon: (
      <svg {...iconProps}>
        <rect x="4" y="4" width="16" height="17" rx="2" />
        <path d="M9 2.5h6v3H9z" />
        <path d="m8.5 13 2.3 2.3L15.5 10.5" />
      </svg>
    ),
  },
  {
    key: "results",
    label: "レポート作成",
    icon: (
      <svg {...iconProps}>
        <path d="M14 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9Z" />
        <path d="M14 3v6h6" />
        <line x1="8.5" y1="17" x2="8.5" y2="14" />
        <line x1="12" y1="17" x2="12" y2="12" />
        <line x1="15.5" y1="17" x2="15.5" y2="15" />
      </svg>
    ),
  },
];

interface SidebarProps {
  activeView: string;
  onNavigate: (view: string) => void;
}

export default function Sidebar({ activeView, onNavigate }: SidebarProps) {
  return (
    <nav className="sidebar">
      <ul className="sidebar-menu">
        {MENU_ITEMS.map((item) => (
          <li
            key={item.key}
            className={`sidebar-item ${activeView === item.key ? "active" : ""}`}
            onClick={() => onNavigate(item.key)}
          >
            <span className="sidebar-icon">{item.icon}</span>
            <span className="sidebar-label">{item.label}</span>
          </li>
        ))}
      </ul>
      <div className="sidebar-version">v0.6.0</div>
    </nav>
  );
}
