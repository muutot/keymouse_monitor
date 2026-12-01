import type { CSSProperties } from "react";
import { appName } from "./lib";

/**
 * One shared app avatar for every surface: real icon when resolved, letter
 * fallback otherwise. Callers pass their sizing/tone classes through so each
 * surface keeps its own geometry:
 * - `letterClass` — full classes for the fallback span (avatar + tone chip)
 * - `iconClass` — extra classes for the <img> (size variant)
 * - `letterStyle` — optional inline style for the fallback span
 */
export function AppIcon({
  app,
  icon,
  letterClass = "",
  iconClass = "",
  letterStyle,
}: {
  app: string;
  icon?: string;
  letterClass?: string;
  iconClass?: string;
  letterStyle?: CSSProperties;
}) {
  if (icon) {
    return (
      <img
        className={"app-icon-plate " + iconClass}
        src={icon}
        alt=""
        draggable={false}
      />
    );
  }
  return (
    <span className={letterClass} style={letterStyle}>
      {appName(app).slice(0, 1).toUpperCase()}
    </span>
  );
}
