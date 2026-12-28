import type { ExportFormat } from "./types";

const TRANSCRIPT_EXTENSIONS: Record<ExportFormat, true> = {
  srt: true,
  txt: true,
  json: true,
  docx: true,
};

function basenameStart(path: string): number {
  return Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\")) + 1;
}

/** A directory or a dot-only path is not a destination filename. */
export function hasExportFilename(path: string): boolean {
  const basename = path.slice(basenameStart(path));
  return basename.length > 0 && !/^\.+$/.test(basename);
}

/** Normalize only the last known extension, keeping the rest of the path intact. */
export function normalizeExportPath(path: string, format: ExportFormat): string {
  if (!hasExportFilename(path)) return path;

  const start = basenameStart(path);
  const dot = path.lastIndexOf(".");
  const extension = dot > start ? path.slice(dot + 1).toLowerCase() : "";

  if (extension === format) return path;
  if (Object.prototype.hasOwnProperty.call(TRANSCRIPT_EXTENSIONS, extension)) {
    return `${path.slice(0, dot)}.${format}`;
  }

  return `${path.replace(/\.+$/, "")}.${format}`;
}
