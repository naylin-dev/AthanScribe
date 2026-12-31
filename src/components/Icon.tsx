import type { HTMLAttributes } from "react";

/**
 * Material Symbols glyph rendered from the locally bundled icon font.
 *
 * Icons are drawn by the "Material Symbols Outlined" font face declared in
 * `styles.css`, so no network or SVG sprite is needed at runtime.
 */
interface IconProps extends Omit<HTMLAttributes<HTMLSpanElement>, "children"> {
  name: string;
  size?: number;
}

export default function Icon({ name, size = 18, className, style, ...rest }: IconProps) {
  return (
    <span
      className={`material-symbols-outlined${className ? ` ${className}` : ""}`}
      style={{ fontSize: `${size}px`, ...style }}
      aria-hidden="true"
      {...rest}
    >
      {name}
    </span>
  );
}
