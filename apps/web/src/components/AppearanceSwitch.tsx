import { THEMES, type Theme } from "../state/useAppearance";

export function AppearanceSwitch({ theme, onChangeTheme }: {
  theme: Theme;
  onChangeTheme: (theme: Theme) => void;
}) {
  return (
    <div className="theme-segment" role="group" aria-label="Appearance">
      {THEMES.map((option) => (
        <button
          key={option.id}
          type="button"
          className="theme-segment-btn"
          data-active={theme === option.id}
          aria-pressed={theme === option.id}
          onClick={() => onChangeTheme(option.id)}
        >
          <span className="control-content">{option.label}</span>
        </button>
      ))}
    </div>
  );
}
