import type { SVGProps } from "react";

export type IconName =
  | "waveform"
  | "history"
  | "cube"
  | "lock"
  | "fileAudio"
  | "play"
  | "hourglass"
  | "checkCircle"
  | "circle"
  | "loader"
  | "xCircle"
  | "edit"
  | "save"
  | "rotateCcw"
  | "copy"
  | "download"
  | "trash"
  | "close"
  | "alertTriangle"
  | "info"
  | "folder"
  | "plus"
  | "refresh"
  | "sliders"
  | "layers"
  | "database"
  | "clock"
  | "upload"
  | "chevronDown"
  | "check"
  | "sun"
  | "moon"
  | "externalLink";

interface IconProps extends Omit<SVGProps<SVGSVGElement>, "name"> {
  name: IconName;
  size?: number;
}

export default function Icon({ name, size = 16, className, ...rest }: IconProps) {
  const paths = (() => {
    switch (name) {
      case "waveform":
        return (
          <>
            <path d="M4 10v4" />
            <path d="M8 7v10" />
            <path d="M12 4v16" />
            <path d="M16 8v8" />
            <path d="M20 10v4" />
          </>
        );
      case "history":
        return (
          <>
            <path d="M3 12a9 9 0 1 0 3-6.7" />
            <path d="M3 4v5h5" />
            <path d="M12 8v4l3 2" />
          </>
        );
      case "cube":
        return (
          <>
            <path d="M12 3l8 4.5v9L12 21l-8-4.5v-9L12 3z" />
            <path d="M12 12l8-4.5" />
            <path d="M12 12L4 7.5" />
            <path d="M12 12v9" />
          </>
        );
      case "lock":
        return (
          <>
            <rect x="5" y="11" width="14" height="9" rx="2" />
            <path d="M8 11V8a4 4 0 0 1 8 0v3" />
          </>
        );
      case "fileAudio":
        return (
          <>
            <path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8l-5-5z" />
            <path d="M14 3v5h5" />
            <path d="M9 14v3" />
            <path d="M12 12v7" />
            <path d="M15 14v3" />
          </>
        );
      case "play":
        return <path d="M8 5v14l11-7z" />;
      case "hourglass":
        return (
          <>
            <path d="M6 3h12" />
            <path d="M6 21h12" />
            <path d="M7 3v4l5 5-5 5v4" />
            <path d="M17 3v4l-5 5 5 5v4" />
          </>
        );
      case "checkCircle":
        return (
          <>
            <circle cx="12" cy="12" r="9" />
            <path d="M8.5 12.5l2.5 2.5 4.5-5" />
          </>
        );
      case "circle":
        return <circle cx="12" cy="12" r="9" />;
      case "loader":
        return <path d="M12 3a9 9 0 0 1 9 9" />;
      case "xCircle":
        return (
          <>
            <circle cx="12" cy="12" r="9" />
            <path d="M9 9l6 6" />
            <path d="M15 9l-6 6" />
          </>
        );
      case "edit":
        return (
          <>
            <path d="M12 20h9" />
            <path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4L16.5 3.5z" />
          </>
        );
      case "save":
        return (
          <>
            <path d="M5 3h11l3 3v15H5z" />
            <path d="M8 3v6h8V3" />
            <path d="M8 21v-7h8v7" />
          </>
        );
      case "rotateCcw":
        return (
          <>
            <path d="M3 12a9 9 0 1 0 3-6.7" />
            <path d="M3 4v5h5" />
          </>
        );
      case "copy":
        return (
          <>
            <rect x="9" y="9" width="11" height="11" rx="2" />
            <path d="M5 15V5a2 2 0 0 1 2-2h10" />
          </>
        );
      case "download":
        return (
          <>
            <path d="M12 3v12" />
            <path d="M7 10l5 5 5-5" />
            <path d="M4 20h16" />
          </>
        );
      case "trash":
        return (
          <>
            <path d="M4 7h16" />
            <path d="M9 7V4h6v3" />
            <path d="M6 7l1 13h10l1-13" />
            <path d="M10 11v6" />
            <path d="M14 11v6" />
          </>
        );
      case "close":
        return (
          <>
            <path d="M6 6l12 12" />
            <path d="M18 6L6 18" />
          </>
        );
      case "alertTriangle":
        return (
          <>
            <path d="M12 3l10 18H2L12 3z" />
            <path d="M12 9v5" />
            <path d="M12 17v.01" />
          </>
        );
      case "info":
        return (
          <>
            <circle cx="12" cy="12" r="9" />
            <path d="M12 11v5" />
            <path d="M12 8v.01" />
          </>
        );
      case "folder":
        return (
          <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7z" />
        );
      case "plus":
        return (
          <>
            <path d="M12 5v14" />
            <path d="M5 12h14" />
          </>
        );
      case "refresh":
        return (
          <>
            <path d="M20 11a8 8 0 0 0-14-4L4 9" />
            <path d="M4 13a8 8 0 0 0 14 4l2-2" />
            <path d="M4 4v5h5" />
            <path d="M20 20v-5h-5" />
          </>
        );
      case "sliders":
        return (
          <>
            <path d="M4 6h6" />
            <path d="M14 6h6" />
            <path d="M4 12h12" />
            <path d="M20 12h0" />
            <path d="M4 18h4" />
            <path d="M12 18h8" />
            <circle cx="12" cy="6" r="2" />
            <circle cx="18" cy="12" r="2" />
            <circle cx="10" cy="18" r="2" />
          </>
        );
      case "layers":
        return (
          <>
            <path d="M12 3l9 5-9 5-9-5 9-5z" />
            <path d="M3 12l9 5 9-5" />
            <path d="M3 16l9 5 9-5" />
          </>
        );
      case "database":
        return (
          <>
            <ellipse cx="12" cy="5" rx="8" ry="3" />
            <path d="M4 5v6c0 1.7 3.6 3 8 3s8-1.3 8-3V5" />
            <path d="M4 11v6c0 1.7 3.6 3 8 3s8-1.3 8-3v-6" />
          </>
        );
      case "clock":
        return (
          <>
            <circle cx="12" cy="12" r="9" />
            <path d="M12 7v5l3 2" />
          </>
        );
      case "upload":
        return (
          <>
            <path d="M12 16V4" />
            <path d="M7 9l5-5 5 5" />
            <path d="M4 20h16" />
          </>
        );
      case "chevronDown":
        return <path d="M6 9l6 6 6-6" />;
      case "check":
        return <path d="M5 12l5 5 9-9" />;
      case "sun":
        return (
          <>
            <circle cx="12" cy="12" r="4" />
            <path d="M12 2v2" />
            <path d="M12 20v2" />
            <path d="M4.9 4.9l1.4 1.4" />
            <path d="M17.7 17.7l1.4 1.4" />
            <path d="M2 12h2" />
            <path d="M20 12h2" />
            <path d="M4.9 19.1l1.4-1.4" />
            <path d="M17.7 6.3l1.4-1.4" />
          </>
        );
      case "moon":
        return <path d="M20.5 14.5A8.5 8.5 0 1 1 9.5 3.5a7 7 0 0 0 11 11z" />;
      case "externalLink":
        return (
          <>
            <path d="M14 4h6v6" />
            <path d="M20 4l-9 9" />
            <path d="M19 14v5a1 1 0 0 1-1 1H6a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h5" />
          </>
        );
      default:
        return null;
    }
  })();

  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.8}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      className={className}
      {...rest}
    >
      {paths}
    </svg>
  );
}
